# ARCHITECTURE.md

Design document for **PatrolOpt**, the security-resource sizing, placement, and
dynamic redeployment optimiser. Audience: contributors and hackathon judges who
want the mathematical model, the operational doctrine, the algorithm choices,
and why they were made. Companion to [AGENTS.md](AGENTS.md) (workflow and
conventions) and [specs/README.md](specs/README.md) (detailed module specs).

## 1. Problem statement & formal model

Naive academic policing optimisers fail on what public-security practitioners
recognize as the **"High-Risk Enclave Problem"**: optimizing over raw incident
counts stacks patrol cars on extreme statistical outliers and dispatches
isolated standard patrol cars into narrow alleys (*vielas*) or high-risk armed
enclaves.

PatrolOpt resolves this by strictly decoupling **Risk Demand** (where incidents
and social exposure exist) from **Operational Feasibility & Doctrine** (where
and how each unit class can safely operate), conditioned on an active operational
**Time-of-Day / Shift Window (`TimeWindow` $w$)** across two operational modes:

1. **Shift Planning & Fleet Sizing (`POST /plan`)**: Given a city demand
   surface for an active shift window $w$ (e.g., `morning_06_12`,
   `afternoon_12_18`, `evening_18_00`, `late_night_00_06`), road-network travel
   times, candidate Base Points (*Pontos-Base*), and policing doctrine, compute
   the efficiency frontier across fleet sizes $P = 1 \dots P_{\max}$, recommend
   the optimal shift fleet $P^*(w)$ against SLA and marginal-gain criteria, and
   output exact unit-to-Base-Point positions.
2. **Dynamic Mid-Shift Redeployment (`POST /rebalance`)**: As live incidents
   lock patrol units out of preventive coverage during the active shift window,
   recommend minimal, hysteresis-controlled relocations of remaining available
   units to plug critical coverage holes without causing citywide "ping-pong"
   movement.

### Spatial sets, shift windows & composite demand

- **Time-of-Day / Shift Windows (`TimeWindow`, $w \in \mathcal{W}$)**: Crime
  incidence, street circulation, and São Paulo traffic speed shift sharply
  across the 24-hour cycle (canonical 6-hour windows: `morning_06_12`,
  `afternoon_12_18`, `evening_18_00`, `late_night_00_06`). Window $w$ slices
  SSP-SP incident counts by `HORA_OCORRENCIA`, modulates diurnal urban
  circulation (daytime office, school, and metro/CPTM commuter hubs vs. evening
  nightlife corridors and late-night residential exposure), and adjusts road
  travel times $t_{ij}(w), t_{jj'}(w)$ for rush-hour vs. late-night congestion.
  Before optimization starts, `solver-core` resolves the single requested
  `time_window` into a flat `ResolvedProblem`, keeping search evaluations
  identical in speed to a static instance.
- **Demand microzones ($I$) & administrative regions ($R$)**: Fine hexagonal H3
  resolution-9 cells (~175 m edge) partitioned into administrative regions
  $r \in R$ (SSP-SP *delegacia* districts / PMESP battalion sectors). Regions
  carry demographic metrics (`pop_density`, `pop_age_index`) and aggregate
  constituent microzone crime and context indicators (`weighted_crimes`,
  `pop_density_norm`, `pop_age_norm`, `circulation_poi_norm`,
  `vulnerability_norm`) into regional attention weight $D_r = \sum_{i \in r} D_i$.
- **Composite Demand Index ($D_i(w) \ge 0$)**: Dampens extreme incident outliers
  via logarithmic scaling modulated by `[0, 1]`-normalised demographic and urban
  context — combining **population density** and **population age** (IBGE Censo
  2022 youth/elderly age-risk profile `pop_age_norm`) alongside diurnal
  circulation POIs and socio-territorial vulnerability:
  $$D_i(w) = \ln(1 + \text{WeightedCrimes}_i(w)) \times \left(w_1 \cdot \widehat{\text{Demog}}_i + w_2 \cdot \widehat{\text{CirculationPOI}}_i(w) + w_3 \cdot \widehat{\text{Vulnerability}}_i + \varepsilon_{\text{base}}\right)$$
  where $\widehat{\text{Demog}}_i = \alpha_{\text{dens}} \cdot \widehat{\text{PopDensity}}_i + \alpha_{\text{age}} \cdot \widehat{\text{PopAge}}_i$
  ($\alpha_{\text{dens}} + \alpha_{\text{age}} = 1$, default $0.65 / 0.35$;
  equivalently an explicit 4-factor blend with $w_{\text{dens}} = w_1 \alpha_{\text{dens}}$
  and $w_{\text{age}} = w_1 \alpha_{\text{age}}$). For flat single-window
  instances without `time_windows`, $D_i(w)$ reduces cleanly to $D_i$.
- **Candidate Base Points ($J$)**: Actionable street-network stand positions
  extracted from OpenStreetMap (intersections, arterials, perimeter access
  corridors bordering `RestrictedRoad` / `HighArmedRisk` sectors, squares,
  bridge/viaduct/tunnel exits) — never arbitrary hexagon centroids that may
  fall on rivers, rail yards, or steep hillsides.
- **Road travel times ($t_{ij}(w)$, $t_{jj'}(w)$)**: Precomputed directional road
  travel times via OSRM / OSM routing graphs (replacing straight-line distance),
  scaled by per-window traffic congestion multipliers (or precomputed
  time-of-day routing profiles) so rush-hour bottlenecks compress vehicle reach
  relative to late-night free-flow conditions.

### Probabilistic saturation coverage & doctrine

Unlike binary step-radius MCLP, PatrolOpt models diminishing marginal returns
naturally via probabilistic coverage effectiveness $p_{ij, t} \in [0, 1]$ for
unit type $t$ stationed at Base Point $j$ covering microzone $i$ (analogous to
Daskin's 1983 MEXCLP, generalized to heterogeneous road travel times):

$$C_i(x) = 1 - \prod_{u \in U_{\text{avail}}} \left(1 - p_{i, x_u, \text{type}(u)}\right), \qquad \text{UncoveredRisk}(x) = \sum_{i \in I} D_i \cdot (1 - C_i(x))$$

Hard operational doctrine constraints govern feasible placements $x$:

- **`ZoneTier` & `UnitType` compatibility (macro-polygon/sector + microzone/PB)**:
  Dangerous-region classifications (`RegularUrban < RestrictedRoad < HighArmedRisk`)
  apply at **both** the macro-polygon/sector level (armed-risk intelligence
  enclaves, steep/precarious GeoSampa sectors) and the microzone/Base-Point
  level (local OSM road geometry, slope $>18\%$, micro-risk) via `max`-severity
  inheritance. MVP models 3 unit types: `StandardPatrol` (*Radiopatrulha*),
  `MotoPatrol` (*Motopatrulha*), and `TacticalUnit` (*Unidade Tática*).
- **Interior exclusion, perimeter containment & tactical pairing**: Interior
  Base Points inside `RestrictedRoad` polygons/microzones exclude
  `StandardPatrol` (and `TacticalUnit` unless `car_passable`), allowing
  `MotoPatrol`; interior Base Points inside `HighArmedRisk` polygons/sectors
  exclude both `StandardPatrol` and `MotoPatrol`, permitting `TacticalUnit`
  only under mandatory force pairing (`min_paired_units >= 2`). Meanwhile,
  exterior arterial/throat Base Points (`is_perimeter_access: true`) along
  the boundary of restricted polygons/sectors remain eligible for
  `StandardPatrol`, `MotoPatrol`, and `TacticalUnit` to maintain perimeter
  containment (attenuated border coverage $\gamma_{\text{perim}}$) and cover
  adjacent urban cells.
- **Physical stacking caps**: `max_units` per Base Point $j$ and per region $r$.

### Extension 1 — Territorial equity (soft search penalty + hard SLA gate)

Let $c_r(x) = \frac{\sum_{i \in r} D_i C_i(x)}{D_r}$ be the demand-weighted
coverage fraction of region $r \in R$, where $D_r = \sum_{i \in r} D_i$ encodes
the region's combined historical crime severity, demographic exposure
(`pop_density` / `pop_density_norm`, `pop_age_index` / `pop_age_norm`), POI
activity, and socio-territorial vulnerability. Enforcing hard per-region floors inside local search renders
small-$P$ states ($P = 1 \dots 10$) infeasible during fleet-sizing sweeps.
PatrolOpt therefore combines:

1. **Soft floor + maximin penalties inside the search objective**:
   $$\text{EquityPenalty}(x) = -\lambda_1 \min_{r \in R} c_r(x) + \lambda_2 \sum_{r \in R} \max(0, f_r - c_r(x)) \cdot D_r$$
   lifting the worst-off district ($\lambda_1$, cf. Marín et al. 2023) and
   pricing regional floor deficits weighted by regional attention $D_r$
   ($\lambda_2$, with floors $f_r$ optionally informed by regional age-risk and
   vulnerability metrics).
2. **Hard floor / SLA gating when recommending $P^*$**: A candidate fleet size
   $P$ is flagged SLA-compliant only once regional floors and citywide coverage
   / response-time targets are met.

### Extension 2 — Optimal fleet sizing ($P^*$)

Instead of assuming a fixed fleet $P$, shift planning solves across
$P = 1 \dots P_{\max}$ using two complementary criteria (detailed in
[specs/04-fleet-sizing-and-shift-planning.md](specs/04-fleet-sizing-and-shift-planning.md)):

1. **Marginal cost-benefit**: $\min_{P, x} \text{UncoveredRisk}(x) + \text{EquityPenalty}(x) + \sum_{u=1}^P C_{\text{unit}}(\text{type}(u))$.
2. **Efficiency frontier ("elbow curve") + SLA target**: Returns the full curve
   `(P, pct_risk_covered, mean_response_time_min, marginal_gain_pct)` in
   $< 100\text{ ms}$ and pinpoints $P^*$ via SLA satisfaction or the inflection
   point where marginal coverage gain drops below $\epsilon_{\text{elbow}}$
   (e.g. $< 0.8\%$ per additional unit).

*(Note: Multi-scenario stochastic matrices `(K, |I|)` and CVaR objectives were
deliberately dropped in favour of composite demand dampening, policing
doctrine, fleet sizing, and dynamic redeployment; diurnal shift variation is
resolved deterministically per active `TimeWindow` into a flat
`ResolvedProblem` before search — see §4 and §8.)*

### Extension 3 — Dynamic mid-shift redeployment (`/rebalance`)

During an active shift, each unit $u$ is either `Available(current_pb)`
(generating preventive coverage) or `BusyOnIncident(incident_zone, release_eta)`
(locked on a call, contributing zero preventive coverage). When units leave
Zone A for an incident in Zone B, PatrolOpt repairs the resulting coverage hole
while preventing citywide "ping-pong" cascades via movement hysteresis:

$$\min_{x} \; \text{UncoveredRisk}(x) + \text{EquityPenalty}(x) + \lambda_{\text{dist}} \sum_{u \in U_{\text{avail}}} t_{\text{pb}}(x_u^{\text{curr}}, x_u) + \lambda_{\text{switch}} \sum_{u \in U_{\text{avail}}} \mathbb{I}(x_u \neq x_u^{\text{curr}})$$

subject to three hard operational constraints:
1. **`max_relocations`**: At most $K$ units (e.g. 2–3) move per event.
2. **`max_reposition_minutes`**: No available unit travels more than $X$ minutes
   (e.g. 8 min) to cover a temporary vacuum.
3. **`min_gain_threshold`**: If net risk reduction falls below threshold, zero
   units move.

## 2. System overview & specification map

Three tiers with a strict versioned JSON data contract (`"schema": 1`):

```
┌────────────┐   artefacts    ┌──────────────────────┐   REST/JSON   ┌────────────┐
│ Python ETL │ ─────────────> │  Rust solver         │ <──────────── │  React web │
│ + MILP     │  (instance.*)  │  core + HTTP API/CLI │ ────────────> │  frontend  │
│   oracle   │                │  (/plan, /rebalance) │               │  (presets) │
└────────────┘                └──────────────────────┘               └────────────┘
```

Deep-dive specifications live in `specs/`:

| Spec File | Scope |
|---|---|
| [specs/01-architecture-and-scope.md](specs/01-architecture-and-scope.md) | High-risk enclave problem, pivot rationale, `TimeWindow` separation, São Paulo context, MVP guardrails |
| [specs/02-spatial-and-demand-model.md](specs/02-spatial-and-demand-model.md) | H3 res-9 grid $I$, regions $R$, OSM Base Points $J$, OSRM $t_{ij}$, composite $D_i$ (incl. `pop_age_norm`) & $D_r$, $1 - \prod(1 - p_{ij})$ |
| [specs/03-operational-doctrine.md](specs/03-operational-doctrine.md) | Macro/micro `ZoneTier`, 3 `UnitType`s, perimeter containment, pairing, caps, regional equity |
| [specs/04-fleet-sizing-and-shift-planning.md](specs/04-fleet-sizing-and-shift-planning.md) | Marginal cost-benefit, $P = 1 \dots P_{\max}$ elbow curve, SLA & inflection $P^*$ |
| [specs/05-dynamic-redeployment.md](specs/05-dynamic-redeployment.md) | `Available`/`BusyOnIncident` state machine, hysteresis objective, 3 hard move limits |
| [specs/06-engine-api-and-ui-presets.md](specs/06-engine-api-and-ui-presets.md) | Rust $O(|\mathcal{N}(j)|)$ delta eval, `"schema": 1` JSON contracts, MILP oracle, 3 UI presets |

## 3. Data layer (Python ETL — São Paulo)

| Source | Content | Use |
|---|---|---|
| SSP-SP Transparência | Geocoded BOs (`SPDadosCriminais_YYYY.xlsx`, 2015+) with `HORA_OCORRENCIA` timestamps | Crime severity counts per H3 res-9 microzone & region, sliced across shift `TimeWindow`s (`morning_06_12`, `afternoon_12_18`, `evening_18_00`, `late_night_00_06`) |
| dadoscrimesp.com.br (CC BY-SA) + IBGE Censo 2022 | Delegacia GeoJSON polygons, monthly series, Censo-2022 tract population & age brackets | Region partition `R`, `PopDensity` & `PopAge` (`pop_age_norm`) factors, baseline comparisons |
| GeoSampa | District/sector boundaries, slope/viela & social vulnerability layers | `Vulnerability` factor, macro-polygon/sector & local `RestrictedRoad` / `HighArmedRisk` tier inputs |
| OpenStreetMap + OSRM/OSMnx | SP road graph, intersections, arterials, time-profiled POIs | Candidate Base Points `J`, diurnal `CirculationPOI(w)` factor (office/transit vs. nightlife/residential), base travel times & per-window congestion multipliers yielding $t_{ij}(w), t_{jj'}(w)$ |
| SPSafe (HuggingFace) | Cleaned SSP ETL 2003–2022 | Fallback crime history if raw SSP portal files are unavailable |

Known pitfalls handled in `etl/`:
- **Overlapping SSP categories**: Deduplicate strictly by BO primary key before
  severity weighting; never sum overlapping category tables blindly.
- **Missing or coarse `HORA_OCORRENCIA` timestamps**: Validate and bucket BO
  timestamps into `TimeWindow` slices (`morning_06_12`, `afternoon_12_18`,
  `evening_18_00`, `late_night_00_06`), logging drop or fallback counts whenever
  timestamps are unrecorded or defaulted.
- **Noisy geocoding**: Drop incidents outside the São Paulo study boundary and
  log the drop rate prominently.
- **Offline synthetic fallback (`etl/sources/synthetic.py`)**: Generates a
  seeded spatial instance with H3 cells, road-graph Base Points, `ZoneTier`
  enclaves/alleys, diurnal `time_windows` (shift demand shifts + rush-hour vs.
  late-night congestion multipliers), and travel times so ETL, tests, and demo
  run 100% offline. Always logs a prominent warning when activated.

## 4. Solver core (Rust)

- **`solver-core`**: Pure library (`Problem`, `TimeWindow`, `ResolvedProblem`,
  `Doctrine`, `FleetState`, `Solution`, incremental evaluators, constructive
  greedy, local search, ILS, Ruin & Recreate, Tabu/SA). Zero I/O, zero
  geography math, explicit seeded RNG (`SmallRng` / `ChaCha8Rng`).
- **`TimeWindow` $\to$ `ResolvedProblem` architectural separation**: An
  `instance.json` payload may carry pre-sliced `time_windows` (defining
  window bounds, `car_travel_multiplier` / `moto_travel_multiplier`, and
  `metadata.default_time_window`), per-cell `by_time_window` demand & optional
  `zone_tier` slices (`weighted_crimes(w)`, diurnal `circulation_poi_norm(w)`),
  and per-edge `congestion_by_window` overrides determining $t_{ij}(w), t_{jj'}(w)$
  alongside baseline flat fields. Before any optimization runs, `solver-core`
  resolves the single requested `time_window` (or `hour_of_day` mapped to its
  enclosing window, falling back to `default_time_window`) and active preset
  demand weights into a flat, immutable `ResolvedProblem` containing
  materialized $D_i(w)$, $D_r(w)$, coverage probabilities $p_{ij,t}(w)$, and
  reposition times $t_{jj'}(w)$. Flat single-window instances without
  `time_windows` resolve through the exact same `ResolvedProblem` path.
- **`solver-api` & `solver-cli`**: Stateless `axum` server exposing `POST /plan`,
  `POST /rebalance`, and `GET /healthz`, plus CLI batch commands over the exact
  same `solver-core` functions.

### Microsecond $O(|\mathcal{N}(j)|)$ scalar delta evaluation

Because `TimeWindow` selection happens once upfront during `ResolvedProblem`
materialization rather than across a `(K, |I|)` scenario matrix or CVaR
quickselect inside the search loop, coverage state per microzone $i \in I$
reduces to a single scalar `uncovered_prob[i]` (paired with an exact
`full_cover_count[i]` counter for $p_{ij,t} = 1.0$ numerical safety) and
per-region covered sums `covered_demand_r[r]`. Moving or swapping a unit touches
only $|\mathcal{N}(j)| \approx 15\text{–}30$ neighbouring H3 cells — ~20 scalar
floating-point operations taking microseconds. Consequently, warm-started
heuristic sweeps from $P = 1$ to $P_{\max}$ complete in well under
$100\text{ ms}$ for any selected shift window.

## 5. Module responsibilities

| Module | Owns | Does not |
|---|---|---|
| `etl/` (Python) | SSP-SP/GeoSampa/OSM loaders, `HORA_OCORRENCIA` & congestion `time_windows` slicing → `instance` artefacts; synthetic fallback; HiGHS MILP oracle | runtime optimisation, HTTP serving |
| `solver-core` (Rust lib) | `Problem`, `TimeWindow` $\to$ `ResolvedProblem`, `Doctrine`, `FleetState`, `Solution`, scalar delta evaluators, sizing & rebalance solvers | I/O, networking, GIS routing |
| `solver-api` (Rust bin) | `POST /plan`, `POST /rebalance`, `GET /healthz`, schema validation, bounded-concurrency execution | search heuristics, ETL |
| `web/` (React+TS) | map rendering, interactive Time-of-Day / Shift selector, 3 named presets, fleet-sizing elbow chart, live incident simulator | optimisation logic |

## 6. Validation strategy

1. **Invariants (Rust unit tests)**: Every deployed unit sits on an eligible
   Base Point for its `UnitType`; `max_units` and `min_paired_units >= 2` hold;
   incremental objective equals brute-force recomputation from scratch across
   resolved `TimeWindow` instances.
2. **Contract tests (`tests-contract/`)**: Schema v1 round-trip across Python
   ETL, Rust `solver-core`, and JSON responses.
3. **Gap vs exact MILP oracle (`etl/oracle.py`)**: Because
   $w_i = \ln(1 - C_i) = \sum_{j,t} z_{j,t} \ln(1 - p_{ij,t})$ is linear in
   integer unit counts $z_{j,t}$ and $u_i = \exp(w_i)$ is convex, HiGHS
   (`scipy.optimize.milp`) solves downsampled instances (`instance.small.json`)
   via outer-approximation tangent cuts to give a provable optimality-gap bound.
4. **Reproducibility**: Identical `(instance, time_window, seed, budget)` yields
   byte-for-byte identical `ResolvedProblem` plans and rebalance moves.
5. **Operational sanity**: Interior `HighArmedRisk` and `RestrictedRoad`
   macro-polygons/PBs never receive prohibited unit types (`StandardPatrol`,
   unpaired `TacticalUnit`, or `MotoPatrol` inside `HighArmedRisk`), while
   perimeter PBs remain eligible; small coverage perturbations below
   `min_gain_threshold` trigger zero rebalance moves; switching `TimeWindow`
   (e.g., `morning_06_12` vs. `late_night_00_06`) shifts demand hotspots, travel
   times, and recommended $P^*(w)$ in the expected operational direction.

## 7. Demo story (web frontend)

1. **Interactive Time-of-Day / Shift Selector**: Judge-facing shift toggle
   across São Paulo operational windows (`morning_06_12`, `afternoon_12_18`,
   `evening_18_00`, `late_night_00_06`) showing the demand heatmap $D_i(w)$ and
   Base-Point reach $t_{ij}(w)$ reshape immediately—shifting from daytime
   office/metro corridors under rush-hour congestion to evening nightlife hubs
   and wider late-night corridors—while recomputing recommended optimal fleet
   $P^*(w)$ and unit placements in $< 100\text{ ms}$.
2. **Shift Planning View**: H3 composite-demand surface $D_i(w)$ + OSM Base
   Points + doctrine perimeter containment around high-risk zones + interactive
   **Fleet Sizing Elbow Curve** pinpointing recommended $P^*(w)$ (e.g.
   *"Recommended optimal fleet: 18 units — marginal gain drops below 0.8%/unit
   above this"*).
3. **Live Mid-Shift Dispatch & Rebalance View**: Click a microzone to trigger
   an active incident (locking 1–2 nearby units into `BusyOnIncident`), watch
   the coverage hole appear, and inspect the `/rebalance` recommendation moving
   only 1–2 nearby units within `max_reposition_minutes` using the active
   shift's congestion-adjusted $t_{jj'}(w)$.
4. **Named Operational Presets**: Judge-friendly selector switching cleanly
   between **Stable / Low Movement**, **Balanced**, and **Maximum Response**
   instead of exposing a wall of raw hyperparameter sliders.

## 8. Design decisions log

| Decision | Why | Trade-off |
|---|---|---|
| Pivot from multi-scenario CVaR to doctrine + dynamic rebalance | Public-security & technical judges value operational realism (enclave doctrine, road travel time, fleet sizing, anti-ping-pong dispatch) far more than abstract bootstrap scenarios; removes $O(K)$ evaluator overhead | Stochastic uncertainty is absorbed into expected composite demand $D_i$ + probabilistic coverage $p_{ij,t}$ rather than explicit scenario trees |
| Pre-sliced `time_windows` resolved to flat `ResolvedProblem` | Captures SSP-SP `HORA_OCORRENCIA` shifts, daytime vs. nightlife circulation, and São Paulo rush-hour vs. late-night congestion $t_{ij}(w), t_{jj'}(w)$ while preserving $O(|\mathcal{N}(j)|)$ scalar search without CVaR arrays | Shifts are optimized independently per selected `TimeWindow`; cross-shift carryover relies on `busy_units` rather than a coupled 24-hour multi-period schedule |
| Probabilistic coverage $1 - \prod(1 - p_{ij,t})$ | Naturally models diminishing returns of backup coverage and road-time decay; evaluates in $O(|\mathcal{N}(j)|)$ scalar ops | Nonlinear objective → handled in `etl/oracle.py` via exact log-linear convex outer-approximation cuts in HiGHS |
| Decoupled H3 res-9 demands ($I$) & OSM Base Points ($J$) | Prevents placing vehicles on rivers, hillsides, or off-road hex centroids while keeping fine ~175 m demand granularity | Requires OSM extraction + OSRM/OSMnx travel-time matrix in ETL (backed by synthetic graph fallback) |
| Typed `ZoneTier` & 3 `UnitType`s | Directly solves the limitation noted in early untyped pruning ("forbidden for cars, allowed for motos or paired tactical units") | Slightly richer `Solution` invariant (`allowed_unit_types`, `max_units`, `min_paired_units >= 2`) |
| Soft equity penalty in search + hard SLA gate for $P^*$ | Keeps small-$P$ points on the $P = 1 \dots P_{\max}$ curve feasible while ensuring recommended $P^*$ honours territorial floors | Requires calibrating $(\lambda_1, \lambda_2)$, bundled cleanly inside the 3 named presets |
| 3 Named UI Presets over raw sliders | Prevents cognitive overload during live hackathon judging while exposing meaningful operational trade-offs | Advanced parameter overrides remain available in the API payload for CLI/benchmarks |

## 9. References

- Church & ReVelle (1974), *The maximal covering location problem* — base covering formulation.
- Daskin (1983), *A maximum expected covering location model* (MEXCLP) — probabilistic multi-unit saturation coverage.
- Teitz & Bart (1968), *Heuristic methods for estimating the generalized vertex median* — vertex substitution local search.
- Resende & Werneck (2004), *On the implementation of a swap-based local search for the p-median problem* — fast incremental delta evaluation.
- Schrimpf, Schneider, Stamm-Wilbrandt & Dueck (2000), *Record breaking optimization results using the ruin and recreate principle* — LNS ruin & recreate.
- Brotcorne, Laporte & Semet (2003); Gendreau, Laporte & Semet (2001), *Dynamic ambulance relocation models* — dynamic coverage maintenance with relocation penalties and move budgets.
- Curtin, Hayslett-McCall & Qiu (2010), *Determining optimal police patrol areas with maximal covering and backup covering models* — police patrol covering.
- Marín et al. (2023), *Fairness in maximal covering location problems* (*Computers & OR*) — maximin and floor equity in location coverage.
- Maximo & Nascimento (2024), *A hybrid adaptive ILS for the MCLP* (*ITOR*) — adaptive perturbation ILS.
- SSP-SP Transparência; dadoscrimesp.com.br; GeoSampa; OpenStreetMap — São Paulo data layers (§3).

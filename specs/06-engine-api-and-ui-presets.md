# 06 — Rust Optimization Engine, MILP Oracle, API Contracts & UI Presets

## 1. Rust `solver-core` Architecture & $O(|\mathcal{N}(j)|)$ Evaluator

Per [AGENTS.md](../AGENTS.md), `solver-core` is a pure, deterministic Rust library (`no I/O`, `no globals`, explicit `&mut impl Rng`).

### 1.1 Time-Window Materialization (`ResolvedProblem`)

Rather than evaluating a multi-scenario matrix inside the search loop, `Problem` holds the raw time-invariant instance topology (baseline `microzones`, `base_points`, baseline `travel_pb_to_cell` and `travel_pb_to_pb`, plus optional `time_windows` and per-microzone `by_time_window` overrides). On each `POST /plan` or `POST /rebalance` invocation, `solver-core` resolves a single active `TimeWindow` $w$ and materializes an immutable, flat **`ResolvedProblem`** in `< 1 ms`:

1. **Window Resolution & Validation**:
   - Precedence: explicit `time_window` ID $\to$ catalog entry matching `hour_of_day` (`0..=23` against `[start_hour, end_hour)`, supporting midnight wrap-around when `start_hour > end_hour`, breaking overlapping ties by catalog order) $\to$ `metadata.default_time_window` $\to$ unscaled baseline identity (`car_travel_multiplier = 1.0`, `moto_travel_multiplier = 1.0`, base microzone fields, `meta.time_window = null`).
   - Unknown `time_window` IDs, `hour_of_day` values matching no window, time-window parameters sent against an instance with no `time_windows` catalog, or `(time_window, hour_of_day)` pairs where `hour_of_day` falls outside `time_window` fail loudly with HTTP `422` (`INVALID_TIME_WINDOW` / `CONFLICTING_TIME_WINDOW`).
2. **Microzone Demand & Doctrine Resolution**:
   - For each microzone $i \in I$, resolves `by_time_window.get(w.id)` overrides for `weighted_crimes`, `circulation_poi_norm`, and `zone_tier` (falling back per field to base microzone values).
   - Computes composite demand `demand[i]: f64` ($D_i^{(w)}$) using the active preset weights `(w_1, w_2, w_3)` and demographic blend `(\alpha_{\text{dens}}, \alpha_{\text{age}})`, regional totals `region_demand[r]: f64` ($D_r^{(w)}$), and `total_demand: f64` ($D_{\text{total}}^{(w)}$).
   - Resolves active per-Base-Point doctrinal eligibility `allowed_unit_types_w[j]` and `min_paired_units_w[j]` whenever a `by_time_window` `zone_tier` override alters interior access rules (`RestrictedRoad` / `HighArmedRisk`).
3. **Congestion-Scaled Travel Times & CSR Packing**:
   - Scales `travel_pb_to_cell` and `travel_pb_to_pb` by `w.car_travel_multiplier` (`StandardPatrol`, `TacticalUnit`) and `w.moto_travel_multiplier` (`MotoPatrol`) to yield $t_{ij,t}^{(w)}$ and $t_{jj',t}^{(w)}$.
   - Evaluates the coverage kernel $p_{ij,t}^{(w)}$ over $t_{ij,t}^{(w)}$ (applying `t_cutoff_min` pruning and active `zone_tier_w` / `perimeter_factor` doctrine), packing surviving `(cell_idx, one_minus_p)` entries into contiguous CSR slices indexed by `(pb_idx, unit_type)`.

Because all demand weights, `zone_tier` filters, and congested travel multipliers are baked into `ResolvedProblem` **once prior to search**, the inner evaluator touches only flat `f64` arrays and CSR slices—performing zero time-window lookups or multiplier math inside candidate moves and strictly preserving **$O(|\mathcal{N}(j)|)$ sub-microsecond delta evaluation**.

### 1.2 Contiguous CSR Adjacency Representation
On `ResolvedProblem` construction, sparse non-zero coverage probabilities $p_{ij,t}^{(w)} > 0$ are packed into Compressed Sparse Row (CSR) slices indexed by `(pb_idx, unit_type)` so neighbor traversal touches contiguous L1-cache-resident memory:

```rust
pub struct CoverageEntry {
    pub cell_idx: u32,
    pub one_minus_p: f64, // (1.0 - p_{ij,t}^{(w)}) in (0.0, 1.0)
}
```

*(Using `f64` for incremental product updates avoids cumulative floating-point drift across thousands of swap evaluations while occupying only 12–16 bytes per non-zero edge; periodic exact recomputation every $2^{14}$ moves guarantees zero numerical drift.)*

### 1.3 Microsecond Scalar Delta Evaluation
Maintain an evaluator state over all microzones $i \in 0..|I|$ and regions $r \in 0..|R|$ against `ResolvedProblem`:
- `uncovered_prob[i]: f64` — current $\prod_{u \in U_{\text{avail}}} (1 - p_{i, x_u, \text{type}(u)}^{(w)})$
- `total_uncovered_risk: f64` — current $\sum_{i \in I} D_i^{(w)} \cdot \text{uncovered\_prob}[i]$
- `covered_demand_r[r]: f64` — current $\sum_{i \in r} D_i^{(w)} \cdot (1 - \text{uncovered\_prob}[i])$

**Evaluating a candidate single-unit move $u: j_{\text{old}} \to j_{\text{new}}$**:
1. For each `(i, q_old)` in `neighbors(j_old, type(u))`:
   - `u_after_rem = uncovered_prob[i] / q_old` *(safe since $p_{\max} \le 0.95 \implies q_{\text{old}} \ge 0.05$)*
   - Accumulate $\Delta \text{UncoveredRisk}$ and regional delta $\Delta \text{cov}_r[\text{region}[i]]$.
2. For each `(i, q_new)` in `neighbors(j_new, type(u))`:
   - Multiply current (or post-removal, if $i \in \mathcal{N}(j_{\text{old}}) \cap \mathcal{N}(j_{\text{new}})$) uncovered probability by `q_new` and accumulate deltas.
3. Recompute $\min_r c_r$ and $\sum_r \max(0, f_r - c_r) D_r^{(w)}$ over $|R|$ regions ($|R| \le 100$ in São Paulo, taking ~100 nanoseconds).

Because $|\mathcal{N}(j)| \approx 15\text{–}30$ H3 resolution-9 cells within $T_{\max}$, a full move evaluation executes **~40–60 scalar float operations (< 0.5 µs)**—over $100\times$ faster than multi-scenario CVaR arrays.

### 1.4 Heuristic Search Pipeline

| Mode | Constructive Phase | Intensification / Metaheuristic | Target Latency |
|---|---|---|---|
| **Static Fleet Sweep (`POST /plan`)** | Materializes `ResolvedProblem` for active `time_window` / `hour_of_day`, subtracts any pre-committed `busy_units` from `p_max`/`fleet_pool` (zero preventive coverage, fixed/immovable), then runs greedy marginal gain per unit cost (atomic 2-unit `TacticalUnit` pair insertion on `HighArmedRisk` PBs + regional deficit bonus). | First-improvement relocate/swap local search + Adaptive Iterated Local Search (ILS) / geographically coherent Ruin & Recreate, warm-started sequentially across $P = \max(1, P_{\text{busy}}) \dots P_{\max}$. | **$< 100\text{ ms}$** for full $P = 1 \dots 35$ curve |
| **Dynamic Rebalance (`POST /rebalance`)** | Materializes `ResolvedProblem` for active `time_window` / `hour_of_day`, runs mandatory doctrinal safety repair (if an isolated `TacticalUnit` exists in `HighArmedRisk` or active `zone_tier` override restricts a unit's PB) + greedy 1-to-$K_{\max}$ move construction within $\mathcal{R}^{(w)}(u)$ (`t_pb^(w) <= max_reposition_minutes`) minimizing $J_{\text{rebal}}$ (explicit transit $\lambda_{\text{dist}}$ + fixed move $\lambda_{\text{switch}}$ costs). | Bounded $k$-move local search / branch-and-bound over reachable set $\mathcal{R}^{(w)}(u)$ ($|\mathcal{R}^{(w)}(u)| \approx 20$, $K_{\max} \le 4$) + `min_gain_threshold` hysteresis gate. | **$< 5\text{ ms}$** per incident event |

---

## 2. SciPy / HiGHS MILP Optimality-Gap Oracle (`etl/oracle.py`)

To benchmark heuristic quality honestly on downsampled instances (`data/processed/instance.small.json`, ~200 H3 cells $\times$ ~80 Base Points) as mandated by [AGENTS.md](../AGENTS.md), `etl/oracle.py` formulates the nonlinear probabilistic coverage objective as an exact **Mixed-Integer Linear Program with Convex Outer-Approximation Tangent Cuts** solved by `scipy.optimize.milp` (HiGHS), accepting `--time-window` / `--hour-of-day` and applying the identical `TimeWindow` demand, `zone_tier`, and travel-multiplier resolution rules as `solver-core`:

### Mathematical Linearization
Let integer variable $z_{j,t} \in \{0, \dots, \text{max\_units}_j\}$ denote the number of units of type $t$ placed at eligible Base Point $j$.
1. **Exact Log-Domain Linear State**:
   $$w_i = \sum_{j \in J} \sum_{t} \ln(1 - p_{ij,t}) \cdot z_{j,t} \le 0 \qquad \forall i \in I$$
2. **Convex Exponential Epigraph Cuts**:
   Since $u_i = 1 - C_i = \exp(w_i)$ is convex in $w_i \in [W_{\min}, 0]$ and minimized with positive weights $D_i \ge 0$ (and equity shortfall penalties also increase monotonically with $u_i$), any set of tangent hyperplanes at breakpoints $\bar{w}_1, \dots, \bar{w}_M \in [-6.0, 0.0]$ (e.g., $M = 25$ spaced points plus 2 iterative cut-refinement rounds):
   $$u_i \ge \exp(\bar{w}_m) \cdot \left(1 + w_i - \bar{w}_m\right) \qquad \forall i \in I, \; m \in \{1 \dots M\}$$
   provides a **provable global lower bound** on optimal objective value $F_{\text{LB}}^*$ and converges to $< 0.01\%$ approximation error!
3. **Linearized Doctrine & Equity Constraints**:
   - Stacking caps: $\sum_t z_{j,t} \le \text{max\_units}_j$.
   - Tactical pairing on `HighArmedRisk` interior PB $j$: introduce binary $b_j \in \{0, 1\}$ with $2 b_j \le z_{j,\text{Tactical}} \le \text{max\_units}_j \cdot b_j$.
   - Regional coverage $c_r = 1 - \frac{\sum_{i \in r} D_i u_i}{D_r}$, worst-region scalar $\eta \le c_r$, and floor deficit $\xi_r \ge f_r - c_r, \; \xi_r \ge 0$.

---

## 3. Versioned JSON Contracts (`"schema": 1`)

All schemas live in `schemas/` (`instance.v1.schema.json`, `plan_request.v1.schema.json`, `plan_response.v1.schema.json`, `rebalance_request.v1.schema.json`, `rebalance_response.v1.schema.json`) and require `"schema": 1`.

### 3.1 Instance Artefact (`instance.json`)
```json
{
  "schema": 1,
  "metadata": {
    "instance_id": "sao-paulo-v1",
    "region_name": "sao-paulo",
    "data_source": "ssp_sp+geosampa+osm",
    "synthetic_fallback_used": false,
    "demand_epsilon_base": 0.05,
    "default_time_window": "evening_rush"
  },
  "time_windows": [
    {
      "id": "morning_commute",
      "label": "Morning Commute (06:00-10:00)",
      "start_hour": 6,
      "end_hour": 10,
      "day_type": "weekday",
      "car_travel_multiplier": 1.30,
      "moto_travel_multiplier": 1.12
    },
    {
      "id": "afternoon",
      "label": "Afternoon Commercial (10:00-17:00)",
      "start_hour": 10,
      "end_hour": 17,
      "day_type": "weekday",
      "car_travel_multiplier": 1.20,
      "moto_travel_multiplier": 1.08
    },
    {
      "id": "evening_rush",
      "label": "Evening Rush (17:00-22:00)",
      "start_hour": 17,
      "end_hour": 22,
      "day_type": "all",
      "car_travel_multiplier": 1.55,
      "moto_travel_multiplier": 1.20
    },
    {
      "id": "late_night",
      "label": "Late Night (22:00-06:00)",
      "start_hour": 22,
      "end_hour": 6,
      "day_type": "all",
      "car_travel_multiplier": 0.90,
      "moto_travel_multiplier": 0.90
    }
  ],
  "unit_catalog": [
    {
      "unit_type": "StandardPatrol",
      "unit_cost": 1.0,
      "p_max": 0.88,
      "tau_sla_min": 5.0,
      "kappa": 1.0,
      "t_cutoff_min": 12.0,
      "allowed_zone_tiers": ["RegularUrban"],
      "high_risk_min_paired": null,
      "available_units": 14
    },
    {
      "unit_type": "MotoPatrol",
      "unit_cost": 0.65,
      "p_max": 0.85,
      "tau_sla_min": 4.0,
      "kappa": 1.1,
      "t_cutoff_min": 10.0,
      "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad"],
      "high_risk_min_paired": null
    },
    {
      "unit_type": "TacticalUnit",
      "unit_cost": 2.2,
      "p_max": 0.92,
      "tau_sla_min": 6.0,
      "kappa": 0.9,
      "t_cutoff_min": 14.0,
      "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad", "HighArmedRisk"],
      "high_risk_min_paired": 2
    }
  ],
  "regions": [
    {
      "region_id": "dp_001_se",
      "name": "01º DP - Sé",
      "coverage_floor": 0.60,
      "max_response_min": 6.0,
      "max_units": 8,
      "pop_density": 12450.0,
      "pop_age_index": 0.48
    }
  ],
  "microzones": [
    {
      "cell_id": 0,
      "h3_index": "89a8100c2abffff",
      "lat": -23.5505,
      "lon": -46.6333,
      "region_id": "dp_001_se",
      "zone_tier": "RegularUrban",
      "weighted_crimes": 14.5,
      "pop_density_norm": 0.42,
      "pop_age_norm": 0.48,
      "circulation_poi_norm": 0.96,
      "vulnerability_norm": 0.58,
      "by_time_window": {
        "morning_commute": {
          "weighted_crimes": 11.2,
          "circulation_poi_norm": 0.92
        },
        "evening_rush": {
          "weighted_crimes": 22.8,
          "circulation_poi_norm": 0.98
        },
        "late_night": {
          "weighted_crimes": 9.4,
          "circulation_poi_norm": 0.25,
          "zone_tier": "RestrictedRoad"
        }
      }
    }
  ],
  "base_points": [
    {
      "pb_id": 0,
      "external_id": "osm_node_18392011",
      "name": "Praça da Sé / Av. Rangel Pestana",
      "lat": -23.5512,
      "lon": -46.6341,
      "region_id": "dp_001_se",
      "zone_tier": "RegularUrban",
      "is_perimeter_access": false,
      "allowed_unit_types": ["StandardPatrol", "MotoPatrol", "TacticalUnit"],
      "min_paired_units": 1,
      "max_units": 2
    }
  ],
  "travel_pb_to_cell": [
    { "pb_id": 0, "cell_id": 0, "car_minutes": 1.4, "moto_minutes": 1.1, "perimeter_factor": 1.0 }
  ],
  "travel_pb_to_pb": [
    { "from_pb_id": 0, "to_pb_id": 1, "car_minutes": 3.2, "moto_minutes": 2.4 }
  ]
}
```
*(Reach and stacking: optional `metadata.reference_fleet_size` (integer $\ge 1$) is the fleet size at which the catalog reach applies; the solver scales each vehicle's reach by $\sqrt{N_{\text{ref}}/N}$ (clamped to `[0.5, 2.0]`) and reports `meta.reach_scale` and `meta.effective_reach`. `base_points[].max_units` above `1` lets several vehicles share a base point where demand is high; overrides `workload_beta`, `reach_scale_min`, `reach_scale_max` and `reference_fleet_size` tune both behaviours. See [02-spatial-and-demand-model.md](02-spatial-and-demand-model.md) §4.2.1–4.2.2.)*

*(Fleet size: each `unit_catalog[]` entry may carry `available_units` (integer $\ge 0$) — how many vehicles of that type exist for the shift. The ETL always emits it. `/plan` deploys every available vehicle (bounded by `p_max`, doctrine and site/region caps) while a placement still adds coverage; a request `fleet_pool` overrides the instance counts. Instances without the field fall back to `p_max` only, with a warning in `meta.warnings`.)*

*(Optional time-of-day fields: `metadata.default_time_window` (`string | null`), top-level `time_windows` (`id`, `label`, `start_hour` $\in 0..23$, `end_hour` $\in 0..24$ with `start_hour > end_hour` wrapping across midnight, `day_type` $\in \{\text{"weekday"}, \text{"weekend"}, \text{"all"}\}$, `car_travel_multiplier > 0`, `moto_travel_multiplier > 0`), and `microzones[].by_time_window` (`Record<string, { weighted_crimes?, circulation_poi_norm?, zone_tier? }>`) are all optional in `schemas/instance.v1.schema.json`, preserving backwards compatibility with legacy single-shift instances. Every `default_time_window` and `by_time_window` key must reference a unique `time_windows[].id`; omitted override keys inherit the base microzone attribute.)*

*(Optional demographic fields: `regions[].pop_density` ($\ge 0$), `regions[].pop_age_index` ($\in [0, 1]$), and `microzones[].pop_age_norm` ($\in [0, 1]$) are optional in `schemas/instance.v1.schema.json`. When age-risk data is supplied, `solver-core` computes $\widehat{\text{Demog}}_i = 0.65 \cdot \text{pop\_density\_norm}_i + 0.35 \cdot \widehat{\text{PopAge}}_i$ (default $(\alpha_{\text{dens}}, \alpha_{\text{age}}) = (0.65, 0.35)$) feeding into composite demand $D_i$, using `microzones[].pop_age_norm` or falling back to the parent region's `regions[].pop_age_index` when microzone `pop_age_norm` is omitted; when neither `pop_age_norm` nor `pop_age_index` is present, $\widehat{\text{Demog}}_i$ falls back cleanly to `pop_density_norm` ($\alpha_{\text{dens}} = 1.0, \alpha_{\text{age}} = 0.0$) per [02-spatial-and-demand-model.md](02-spatial-and-demand-model.md) §3.)*

### 3.2 `POST /plan` — Shift Planning & Fleet Sizing

**Request**:
```json
{
  "schema": 1,
  "instance_ref": "sao-paulo-v1",
  "time_window": "evening_rush",
  "preset": "balanced",
  "p_max": 30,
  "fleet_pool": {
    "StandardPatrol": 20,
    "MotoPatrol": 6,
    "TacticalUnit": 4
  },
  "busy_units": [
    {
      "unit_id": "RP-09",
      "unit_type": "StandardPatrol",
      "incident_cell_id": 412,
      "release_eta_min": 22.0
    }
  ],
  "sla": {
    "min_coverage_pct": 85.0,
    "max_mean_response_min": 5.0,
    "elbow_min_marginal_gain_pct": 0.8
  },
  "solver": {
    "algo": "ils",
    "seed": 1,
    "budget_ms": 80
  }
}
```
*(Inline `"instance": { ... }` is also accepted in place of `"instance_ref"`. Both `"time_window"` (optional `string` referencing `instance.time_windows[].id`) and `"hour_of_day"` (optional `integer` in `0..=23`) are accepted; resolution follows `time_window` $\to$ `hour_of_day` $\to$ `instance.metadata.default_time_window` $\to$ unscaled baseline (`meta.time_window: null`), returning HTTP `422` (`INVALID_TIME_WINDOW` / `CONFLICTING_TIME_WINDOW`) if an ID is unknown, an hour matches no window, a window is requested on an instance lacking `time_windows`, or both are supplied and disagree. `"busy_units"` is optional and defaults to `[]`; each element carries `unit_id`, `unit_type`, `incident_cell_id`, and `release_eta_min`, matching `BusyOnIncident` operational semantics from §3.3 / [05-dynamic-redeployment.md](05-dynamic-redeployment.md). Pre-committed busy units contribute zero preventive coverage, remain fixed/immovable during planning without consuming `max_units_pb` or satisfying `min_paired_units >= 2`, and count against `p_max` and `fleet_pool[unit_type]`. Requests where `len(busy_units) > p_max` or per-type busy counts exceed `fleet_pool` fail validation with HTTP `422`.)*

**Response**:
```json
{
  "schema": 1,
  "recommended_p": 18,
  "recommendation_basis": "sla_target_met",
  "elbow_p": 19,
  "summary_banner": "Recommended optimal fleet for Evening Rush (17:00-22:00): 18 units (17 available at Base Points + 1 pre-committed busy; covers 86.2% of weighted risk at 4.7 min mean response; above 19 units, marginal gain drops below 0.8% per unit).",
  "sizing_curve": [
    {
      "p": 1,
      "pct_risk_covered": 0.0,
      "marginal_risk_gain_pct": 0.0,
      "mean_response_time_min": 15.0,
      "worst_region_coverage_pct": 0.0,
      "equity_floors_met": false,
      "sla_met": false
    },
    {
      "p": 2,
      "pct_risk_covered": 14.8,
      "marginal_risk_gain_pct": 14.8,
      "mean_response_time_min": 11.9,
      "worst_region_coverage_pct": 0.0,
      "equity_floors_met": false,
      "sla_met": false
    }
  ],
  "recommended_allocation": {
    "p": 18,
    "assignments": [
      { "unit_id": "RP-01", "unit_type": "StandardPatrol", "pb_id": 0 },
      { "unit_id": "TAT-01", "unit_type": "TacticalUnit", "pb_id": 14 },
      { "unit_id": "TAT-02", "unit_type": "TacticalUnit", "pb_id": 14 }
    ],
    "per_region": [
      { "region_id": "dp_001_se", "coverage_pct": 89.4, "floor_pct": 60.0, "mean_response_min": 3.8, "floor_met": true }
    ]
  },
  "meta": { "algo": "ils", "seed": 1, "elapsed_ms": 42, "time_window": "evening_rush" }
}
```
*(In the response, `sizing_curve[].p`, `recommended_p`, and `recommended_allocation.p` report the **total shift fleet budget** $P = P_{\text{busy}} + P_{\text{avail}}$, starting at $P = \max(1, P_{\text{busy}})$. Above, with 1 busy unit `RP-09`, `p = 1` has zero available units and `0.0%` coverage, while `recommended_allocation.assignments` lists the $18 - 1 = 17$ available Base-Point placements — abbreviated above — alongside `RP-09` remaining committed on its incident. `meta.time_window` (`string | null`) echoes the resolved `TimeWindow` ID.)*

### 3.3 `POST /rebalance` — Dynamic Mid-Shift Redeployment

**Request**:
```json
{
  "schema": 1,
  "instance_ref": "sao-paulo-v1",
  "hour_of_day": 18,
  "preset": "balanced",
  "units": [
    { "unit_id": "RP-01", "unit_type": "StandardPatrol", "state": "BusyOnIncident", "incident_cell_id": 412, "release_eta_min": 25.0, "prior_pb_id": 0 },
    { "unit_id": "RP-02", "unit_type": "StandardPatrol", "state": "Available", "current_pb_id": 7 },
    { "unit_id": "MOTO-01", "unit_type": "MotoPatrol", "state": "Available", "current_pb_id": 11 }
  ],
  "overrides": null,
  "solver": { "seed": 1, "budget_ms": 15 }
}
```
*(Both optional `"time_window"` and `"hour_of_day"` (`0..=23`) are accepted with identical precedence and `422` validation as `POST /plan`; here `"hour_of_day": 18` resolves to `"evening_rush"` (`17:00–22:00`). Both coverage-hole evaluation $D_i^{(w)}, p_{ij,t}^{(w)}$ and reposition travel times $t_{\text{pb}}^{(w)}$—governing `max_reposition_minutes`, $\lambda_{\text{dist}}$, and returned `transit_minutes`—use the resolved window's vehicle-class travel multipliers.)*

**Response**:
```json
{
  "schema": 1,
  "rebalance_triggered": true,
  "trigger_reason": "coverage_hole_exceeded_hysteresis",
  "relocations": [
    {
      "unit_id": "RP-02",
      "unit_type": "StandardPatrol",
      "from_pb_id": 7,
      "to_pb_id": 0,
      "transit_minutes": 6.7,
      "reason": "Backfills high-exposure gap opened in 01º DP - Sé"
    }
  ],
  "metrics": {
    "pre_incident_coverage_pct": 86.2,
    "degraded_coverage_pct": 78.9,
    "post_rebalance_coverage_pct": 84.1,
    "hole_recovered_pct": 71.2,
    "units_moved": 1,
    "total_transit_minutes": 6.7
  },
  "meta": { "seed": 1, "elapsed_ms": 2, "time_window": "evening_rush" }
}
```
*(Above, baseline `4.3 min` car transit scales by `evening_rush` `car_travel_multiplier = 1.55` to `6.7 min`, remaining inside `balanced`'s `8.0 min` `max_reposition_minutes` cap, while `meta.time_window` echoes `"evening_rush"` (`null` when unscaled baseline is used).)*

### 3.4 Error Envelope (`solver-api`)
All validation (`422 Unprocessable Entity`, e.g., `DOCTRINE_VIOLATION`, `INVALID_FLEET_BUDGET`, `INVALID_TIME_WINDOW`, `CONFLICTING_TIME_WINDOW`), not-found (`404`), and internal (`500`) responses use the uniform envelope required by [AGENTS.md](../AGENTS.md):
```json
{
  "error": {
    "code": "DOCTRINE_VIOLATION",
    "message": "Base point pb_id=14 (HighArmedRisk) requires min_paired_units >= 2 for TacticalUnit, got 1."
  }
}
```

---

## 4. Named UI Operational Presets & Time-of-Day Shift Selector (Frontend Guardrail)

Instead of overwhelming judges with 10 raw mathematical sliders, the UI presents **3 named operational profiles** (`preset` field in `/plan` and `/rebalance`, with optional expert override in CLI/API) paired with an orthogonal **Time-of-Day / Shift selector** (`time_window` / `hour_of_day`):

| Parameter | Symbol | `stable_low_move` (*Stable / Low Movement*) | `balanced` (*Balanced* — Default) | `max_response` (*Maximum Response*) |
|---|---|---|---|---|
| **Population Weight** | $w_1$ | `0.40` | `0.35` | `0.25` |
| **Circulation / POI Weight** | $w_2$ | `0.30` | `0.35` | `0.45` |
| **Social Vulnerability Weight** | $w_3$ | `0.30` | `0.30` | `0.30` |
| **Worst-Region Maximin Weight** | $\lambda_1$ | `0.35` | `0.25` | `0.15` |
| **Regional Floor Penalty Weight** | $\lambda_2$ | `2.00` | `1.50` | `1.00` |
| **SLA Target Coverage (%)** | — | `80.0%` | `85.0%` | `90.0%` |
| **SLA Max Mean Response (min)** | — | `6.0` | `5.0` | `4.2` |
| **Elbow Marginal Cutoff (%/unit)** | $\epsilon_{\text{elbow}}$ | `1.0%` | `0.8%` | `0.5%` |
| **Transit Time Penalty** | $\lambda_{\text{dist}}$ | `0.12` | `0.06` | `0.025` |
| **Fixed Move Friction Penalty** | $\lambda_{\text{switch}}$ | `0.60` | `0.30` | `0.12` |
| **Max Relocations per Event** | $K_{\max}$ | `1` | `2` | `4` |
| **Max Reposition Travel (min)** | $T_{\text{reposition}}^{\max}$ | `5.0` | `8.0` | `12.0` |
| **Hysteresis Min Gain (% city risk)** | $\tau_{\text{gain}}$ | `1.5%` | `0.7%` | `0.25%` |

### UI Time-of-Day / Shift Selector
- **Catalog-Driven Shift Pills + Hour Scrubber**: Populated dynamically from `instance.time_windows` (defaulting to `metadata.default_time_window`, typically *Morning Commute*, *Afternoon*, *Evening Rush*, and *Late Night*), with an optional compact `00:00–23:00` hour selector sending `hour_of_day`. When an instance omits `time_windows`, the selector stays hidden/disabled cleanly.
- **Orthogonal to Operational Preset**: Switching the shift re-runs `POST /plan` / `POST /rebalance` with the selected `time_window` (or `hour_of_day`) while holding the chosen preset constant—immediately updating the H3 composite-demand heat layer, active `ZoneTier` overlays, congested reachability rings, optimal $P^*$ elbow curve, and real active-hour `transit_minutes` without introducing raw tuning sliders.

### Operational Meaning for Judges
- **Stable / Low Movement**: Prioritizes territorial continuity and neighborhood familiarity; moves at most 1 nearby unit within 5 minutes and only when a major coverage hole opens.
- **Balanced (Default)**: Standard shift profile balancing hotspot deterrence, district equity, and selective 1–2 unit backfills within 8 minutes.
- **Maximum Response**: High-alert surge profile (e.g., major event night or peak Friday robbery window) prioritizing commercial/transit circulation corridors, tighter response times, and aggressive gap recovery.
- **Shift Adaptation Demo**: Under `Balanced`, toggling from *Late Night* (`0.90x` free-flow) to *Evening Rush* (`1.55x` car / `1.20x` moto congestion) lets judges observe $P^*$ rising on the elbow curve to protect response SLAs, and watch `/rebalance` favor nimble `MotoPatrol` units over gridlocked cars.
- **Anti-Churn Move-Cost Discipline Across All Presets**: Every preset explicitly penalizes both per-minute transit downtime ($\lambda_{\text{dist}} \cdot t_{\text{pb}}^{(w)}$) and fixed per-unit dispatch friction ($\lambda_{\text{switch}}$) alongside hard bounds ($K_{\max}, T_{\text{reposition}}^{\max}, \tau_{\text{gain}}$). Consequently, `/rebalance` never needlessly dislodges the entire fleet—even under `max_response`, units move only when expected risk recovery strictly outweighs active-hour transit loss and switching cost (see [05-dynamic-redeployment.md](05-dynamic-redeployment.md) §3–4).

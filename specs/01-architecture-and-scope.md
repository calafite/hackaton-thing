# 01 — System Architecture, Strategic Scope & MVP Guardrails

## 1. Motivation: Solving the "High-Risk Enclave Problem"

Over 90% of academic police-patrol optimization models treat resource allocation as a purely geometric heat-map covering exercise over raw crime counts. Applied to a real Brazilian metropolis such as São Paulo, that naive formulation fails immediately in two ways:

1. **Outlier Monopolization**: A handful of extreme statistical hotspots absorb a disproportionate share of the fleet, stripping ordinary residential and commercial neighborhoods of baseline patrol presence.
2. **Doctrinal Recklessness**: Placing markers on arbitrary grid centroids or maximizing raw hotspot overlap instructs a lone conventional patrol car (*Radiopatrulha*) to park inside a narrow hillside alley (*viela*) where four-wheeled vehicles cannot maneuver, or inside the interior of a high-risk armed enclave where policing doctrine explicitly forbids isolated entry.

**PatrolOpt** is architected around a foundational separation of concerns:

> [!IMPORTANT]
> **Core Principle — Demand vs. Operational Feasibility**
> **Demand ($D_i$)** measures *where risk, human exposure, and vulnerability exist*.
> **Operational Feasibility ($J$, `ZoneTier`, `UnitType`)** governs *where and how each class of security unit can legally, physically, and safely operate*.

Instead of naive hotspot stacking, PatrolOpt produces doctrinally valid deployments: containing high-risk perimeters and escape corridors with conventional units, servicing steep/narrow street networks with motorcycle patrols, enforcing minimum force-pairing rules when tactical units are assigned to high-risk zones, and guaranteeing territorial coverage floors across every administrative district.

---

## 2. Strategic Design Rationale: Operational Realism over Multi-Scenario CVaR

Early exploratory designs considered modelling demand uncertainty via $K$ bootstrap/time-window scenarios (`(K, |I|)` weight matrices) with worst-case or Conditional Value-at-Risk (CVaR) objectives. PatrolOpt deliberately drops multi-scenario stochastic CVaR optimization inside the search loop to invest engineering budget into **operational doctrine, fleet sizing ($P^*$), dynamic mid-shift redeployment, and clean pre-search shift resolution (`TimeWindow`)**:

| Dimension | Multi-Scenario Stochastic / CVaR Approach | PatrolOpt Operational-Realism Architecture |
|---|---|---|
| **Evaluator Complexity** | $O(K \cdot |\mathcal{N}(j)|)$ array updates + $O(K)$ quickselect/sorting per candidate move | **$O(|\mathcal{N}(j)|)$ scalar float updates** (~20 cells $\to$ single `total_uncovered_risk` accumulator over active `ResolvedProblem`) |
| **Single-Move Speed in Rust** | Tens to hundreds of microseconds | **Sub-microsecond to low-microsecond** |
| **Shift Fleet Sizing ($P = 1 \dots P_{\max}$)** | Too costly for interactive full-curve sweeps | **Full efficiency frontier $P^*(w)$ computed in $< 100\text{ ms}$** |
| **Time-of-Day Modeling** | Coupled across $K$ scenarios inside every swap | **Pre-sliced `time_windows` resolved once per request into a flat `ResolvedProblem`** |
| **Mid-Shift Incident Response** | Static pre-shift plan only | **Real-time `/rebalance` with movement hysteresis** |
| **Defensibility Before Judges** | Abstract statistical machinery opaque to public-security practitioners | Directly addresses doctrine, shift SLA justification, fleet budget sizing, and live dispatch reality |

Demand variability and unit contention are still captured cleanly—without scenario matrices—through:
1. **Window-conditioned Composite Demand ($D_i(w)$)** combining `HORA_OCORRENCIA`-sliced crime severity with population, diurnal footfall/POIs, and vulnerability.
2. **Probabilistic diminishing-returns coverage** $C_i(x) = 1 - \prod (1 - p_{ij,t}(w))$, which inherently rewards overlapping backup coverage in high-demand areas while saturating smoothly.
3. **Explicit mid-shift incident state transitions** (`Available` $\leftrightarrow$ `BusyOnIncident`) handled dynamically via `/rebalance` using window-specific $t_{jj'}(w)$.

### 2.1 Architectural Separation: `instance.json` `time_windows` vs. `solver-core` `ResolvedProblem`

Diurnal shifts in crime, urban circulation, and road congestion are essential to São Paulo policing, yet evaluating multiple shift scenarios inside local search would reintroduce $O(K)$ array overhead. PatrolOpt resolves this cleanly at the boundary between data serialization and search:

- **ETL & Data Artefact (`instance.json`)**: May bundle pre-sliced **`time_windows`** (e.g., `morning_06_12`, `afternoon_12_18`, `evening_18_00`, `late_night_00_06` with `car_travel_multiplier`, `moto_travel_multiplier`, and `metadata.default_time_window`), per-microzone `by_time_window` demand & optional `zone_tier` slices (`weighted_crimes(w)`, diurnal `circulation_poi_norm(w)`), and per-edge `congestion_by_window` overrides determining $t_{ij}(w)$ and $t_{jj'}(w)$. Flat single-window artefacts without `time_windows` remain valid.
- **Pre-Search Resolution (`solver-core` $\to$ `ResolvedProblem`)**: Prior to constructive search, ILS, or `/rebalance`, `solver-core` takes the parsed `Problem` and the single requested `time_window` (or `hour_of_day`, defaulting to `metadata.default_time_window`) and materializes a flat, immutable **`ResolvedProblem`** containing:
  1. Window-specific microzone demand $D_i(w)$ and regional demand $D_r(w)$;
  2. Sparse CSR coverage probabilities $p_{ij,t}(w)$ derived from congestion-adjusted $t_{ij}(w)$;
  3. Sparse Base-to-Base reposition times $t_{jj'}(w)$ for dynamic `/rebalance`.
- **Zero Inner-Loop Overhead**: Once `ResolvedProblem` is constructed, every greedy insertion, swap, ILS perturbation, and rebalance move executes purely over scalar per-cell states (`uncovered_prob[i]`, `full_cover_count[i]`, `covered_demand_r[r]`) in **$O(|\mathcal{N}(j)|)$**, preserving microsecond single-move latency and $< 100\text{ ms}$ efficiency frontiers without $K$-scenario CVaR arrays.

---

## 3. Target Geography & Data Ecosystem: São Paulo

PatrolOpt targets the **Municipality of São Paulo**, combining public state/municipal open data with street-network routing:

```mermaid
flowchart LR
    SSP["SSP-SP Transparência\n(Geocoded B.O.s + HORA_OCORRENCIA)"] --> ETL["Python ETL Pipeline\n(etl/pipeline.py)"]
    DADOS["dadoscrimesp.com.br\n(Delegacias + Censo 2022)"] --> ETL
    GEO["GeoSampa\n(Vulnerability + Slope/Vielas)"] --> ETL
    OSM["OpenStreetMap + OSRM\n(PBs, Diurnal POIs, t_ij/t_jj')"] --> ETL
    SYN["Synthetic Fallback\n(etl/sources/synthetic.py)"] -. "Loud fallback if\noffline / missing" .-> ETL

    ETL --> INST["Versioned Artefact\ninstance.json (optional time_windows)"]
    INST --> RES["solver-core Pre-Search\nTimeWindow -> ResolvedProblem"]
    RES --> CORE["Rust Search Engine\n(O(|N(j)|) /plan & /rebalance)"]
    INST --> ORACLE["SciPy/HiGHS MILP Oracle\n(etl/oracle.py)"]
    CORE --> WEB["React + MapLibre UI\n(Shift Selector + 3 Presets)"]
```

Why São Paulo's urban geography and 24-hour rhythm make road-network travel time, `ZoneTier`, and `TimeWindow` essential:
- **Hard Physical Barriers**: The Tietê and Pinheiros rivers, Marginal expressways, surface rail lines (CPTM), and viaducts create severe asymmetry where two points 300 m apart in Euclidean distance require 6–12 minutes of road travel.
- **Diurnal Demand & Circulation Shifts (`TimeWindow`)**:
  - **Incident timestamps (`HORA_OCORRENCIA`)**: SSP-SP *Boletins de Ocorrência* show marked intra-day spatial migration across operational shifts (`morning_06_12`, `afternoon_12_18`, `evening_18_00`, `late_night_00_06`), shifting from daytime pedestrian/transit theft and commercial robbery toward evening street robbery, vehicle crime, and night-corridor risks.
  - **Diurnal urban circulation**: Daytime activity clusters in dense vertical office/retail and transit hubs (Paulista, Centro, Faria Lima/Pinheiros, Sé/Brás metro/CPTM interchanges), whereas evening and late-night exposure migrates toward nightlife districts (Vila Madalena, Augusta, Pinheiros, Moema) and residential perimeters.
  - **Rush-hour vs. late-night congestion ($t_{ij}(w), t_{jj'}(w)$)**: São Paulo peak traffic during `morning_06_12` and `afternoon_12_18` / early `evening_18_00` bottlenecks severely shrinks four-wheeled patrol catchment radii (increasing the relative value of lane-filtering `MotoPatrol` units and lifting optimal shift fleet $P^*(w)$), while `late_night_00_06` free-flow speeds widen Base-Point coverage radii and lower $P^*(w)$.
- **Heterogeneous Urban Fabric**: Dense vertical commercial corridors sit directly adjacent to steep peripheral hillside networks and informal settlements (*vielas* in Paraisópolis, Heliópolis, Brasilândia, Capão Redondo) with starkly different road accessibility and policing doctrine requirements.
- **Administrative Partition ($R$)**: SSP-SP *Distritos Policiais (DPs)* and PMESP Battalion/Company boundaries provide a natural partition for auditing historical under-coverage and enforcing territorial equity floors.

### Offline Execution Guarantee
Per [AGENTS.md](../AGENTS.md), every test suite and demo workflow must run **100% offline**. Whenever raw SSP-SP exports or an OSRM server are absent, `etl/pipeline.py` logs an explicit warning detailing which external inputs were unavailable and invokes `etl/sources/synthetic.py` to generate a realistic seeded synthetic São Paulo-like topology (complete with river/highway barriers, high-risk enclaves, steep *viela* zones, H3 cells, road-graph Base Points, and diurnal `time_windows` with shift-dependent demand and congestion multipliers).

---

## 4. Hackathon MVP Guardrails (Pitfalls to Avoid)

To ensure clean execution, fast verification, and maximum impact during live judging, the MVP enforces three strict scope guardrails:

> [!WARNING]
> **Guardrail 1 — Cap Unit Taxonomy at 3 Archetypal Classes**
> Do **not** model 15–20 specialized police divisions. Restrict `UnitType` to three distinct operational archetypes—`StandardPatrol` (*Radiopatrulha*), `MotoPatrol` (*Motopatrulha*), and `TacticalUnit` (*Unidade Tática*)—each differentiated by per-shift cost, travel-time coverage curve, `allowed_zone_tiers`, and `min_paired_units`. Three types prove the entire doctrinal engine without combinatorial UI clutter.

- **Guardrail 2 — Named UI Operational Presets & Shift Selector Over Raw Sliders**:
  Exposing 10 raw Greek-letter sliders ($w_1, w_2, w_3, \lambda_1, \lambda_2, \lambda_{\text{dist}}, \lambda_{\text{switch}}$, SLA cutoffs) overwhelms judges and invites misconfigured live demos. The frontend surfaces **3 named operational profiles** (*Stable / Low Movement*, *Balanced*, *Maximum Response*) paired with a single **Time-of-Day / Shift (`TimeWindow`) selector** (`morning_06_12`, `afternoon_12_18`, `evening_18_00`, `late_night_00_06`), detailed in [06-engine-api-and-ui-presets.md](06-engine-api-and-ui-presets.md), while keeping raw weights accessible in the underlying API schema for automated benchmarks.
- **Guardrail 3 — Single Source of Optimization Truth (`solver-core`)**:
  Neither Python (`etl/`) nor TypeScript (`web/`) may implement placement, sizing, or rebalancing heuristics. Python only prepares versioned `instance.json` artefacts and runs the offline `scipy.optimize.milp` optimality-gap oracle; React only renders server responses and dispatches `/plan` and `/rebalance` requests.

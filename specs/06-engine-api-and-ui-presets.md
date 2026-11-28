# 06 — Rust Optimization Engine, MILP Oracle, API Contracts & UI Presets

## 1. Rust `solver-core` Architecture & $O(|\mathcal{N}(j)|)$ Evaluator

Per [AGENTS.md](../AGENTS.md), `solver-core` is a pure, deterministic Rust library (`no I/O`, `no globals`, explicit `&mut impl Rng`).

### 1.1 Contiguous CSR Adjacency Representation
On `Problem` construction, sparse coverage probabilities $p_{ij,t} > 0$ are packed into Compressed Sparse Row (CSR) slices indexed by `(pb_idx, unit_type)` so neighbor traversal touches contiguous L1-cache-resident memory:

```rust
pub struct CoverageEntry {
    pub cell_idx: u32,
    pub one_minus_p: f64, // (1.0 - p_{ij,t}) in (0.0, 1.0)
}
```

*(Using `f64` for incremental product updates avoids cumulative floating-point drift across thousands of swap evaluations while occupying only 12–16 bytes per non-zero edge; periodic exact recomputation every $2^{14}$ moves guarantees zero numerical drift.)*

### 1.2 Microsecond Scalar Delta Evaluation
Maintain an evaluator state over all microzones $i \in 0..|I|$ and regions $r \in 0..|R|$:
- `uncovered_prob[i]: f64` — current $\prod_{u \in U_{\text{avail}}} (1 - p_{i, x_u, \text{type}(u)})$
- `total_uncovered_risk: f64` — current $\sum_{i \in I} D_i \cdot \text{uncovered\_prob}[i]$
- `covered_demand_r[r]: f64` — current $\sum_{i \in r} D_i \cdot (1 - \text{uncovered\_prob}[i])$

**Evaluating a candidate single-unit move $u: j_{\text{old}} \to j_{\text{new}}$**:
1. For each `(i, q_old)` in `neighbors(j_old, type(u))`:
   - `u_after_rem = uncovered_prob[i] / q_old` *(safe since $p_{\max} \le 0.95 \implies q_{\text{old}} \ge 0.05$)*
   - Accumulate $\Delta \text{UncoveredRisk}$ and regional delta $\Delta \text{cov}_r[\text{region}[i]]$.
2. For each `(i, q_new)` in `neighbors(j_new, type(u))`:
   - Multiply current (or post-removal, if $i \in \mathcal{N}(j_{\text{old}}) \cap \mathcal{N}(j_{\text{new}})$) uncovered probability by `q_new` and accumulate deltas.
3. Recompute $\min_r c_r$ and $\sum_r \max(0, f_r - c_r) D_r$ over $|R|$ regions ($|R| \le 100$ in São Paulo, taking ~100 nanoseconds).

Because $|\mathcal{N}(j)| \approx 15\text{–}30$ H3 resolution-9 cells within $T_{\max}$, a full move evaluation executes **~40–60 scalar float operations (< 0.5 µs)**—over $100\times$ faster than multi-scenario CVaR arrays.

### 1.3 Heuristic Search Pipeline

| Mode | Constructive Phase | Intensification / Metaheuristic | Target Latency |
|---|---|---|---|
| **Static Fleet Sweep (`POST /plan`)** | Subtracts any pre-committed `busy_units` from `p_max`/`fleet_pool` (zero preventive coverage, fixed/immovable), then runs greedy marginal gain per unit cost (atomic 2-unit `TacticalUnit` pair insertion on `HighArmedRisk` PBs + regional deficit bonus). | First-improvement relocate/swap local search + Adaptive Iterated Local Search (ILS) / geographically coherent Ruin & Recreate, warm-started sequentially across $P = \max(1, P_{\text{busy}}) \dots P_{\max}$. | **$< 100\text{ ms}$** for full $P = 1 \dots 35$ curve |
| **Dynamic Rebalance (`POST /rebalance`)** | Mandatory doctrinal safety repair (if an isolated `TacticalUnit` exists in `HighArmedRisk`) + greedy 1-to-$K_{\max}$ move construction within $\mathcal{R}(u)$ (`t_pb <= max_reposition_minutes`) minimizing $J_{\text{rebal}}$ (explicit transit $\lambda_{\text{dist}}$ + fixed move $\lambda_{\text{switch}}$ costs). | Bounded $k$-move local search / branch-and-bound over reachable set $\mathcal{R}(u)$ ($|\mathcal{R}(u)| \approx 20$, $K_{\max} \le 4$) + `min_gain_threshold` hysteresis gate. | **$< 5\text{ ms}$** per incident event |

---

## 2. SciPy / HiGHS MILP Optimality-Gap Oracle (`etl/oracle.py`)

To benchmark heuristic quality honestly on downsampled instances (`data/processed/instance.small.json`, ~200 H3 cells $\times$ ~80 Base Points) as mandated by [AGENTS.md](../AGENTS.md), `etl/oracle.py` formulates the nonlinear probabilistic coverage objective as an exact **Mixed-Integer Linear Program with Convex Outer-Approximation Tangent Cuts** solved by `scipy.optimize.milp` (HiGHS):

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
    "instance_id": "sao-paulo-night-shift-v1",
    "region_name": "sao-paulo",
    "data_source": "ssp_sp+geosampa+osm",
    "synthetic_fallback_used": false,
    "demand_epsilon_base": 0.05
  },
  "unit_catalog": [
    {
      "unit_type": "StandardPatrol",
      "unit_cost": 1.0,
      "p_max": 0.88,
      "tau_sla_min": 5.0,
      "kappa": 1.0,
      "t_cutoff_min": 12.0,
      "allowed_zone_tiers": ["RegularUrban"],
      "high_risk_min_paired": null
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
      "vulnerability_norm": 0.58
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
*(Fleet size: each `unit_catalog[]` entry may carry `available_units` (integer $\ge 0$) — how many vehicles of that type exist for the shift. The ETL always emits it. `/plan` deploys every available vehicle (bounded by `p_max`, doctrine and site/region caps) while a placement still adds coverage; a request `fleet_pool` overrides the instance counts. Instances without the field fall back to `p_max` only, with a warning in `meta.warnings`.)*

*(Optional demographic fields: `regions[].pop_density` ($\ge 0$), `regions[].pop_age_index` ($\in [0, 1]$), and `microzones[].pop_age_norm` ($\in [0, 1]$) are optional in `schemas/instance.v1.schema.json`. When age-risk data is supplied, `solver-core` computes $\widehat{\text{Demog}}_i = 0.65 \cdot \text{pop\_density\_norm}_i + 0.35 \cdot \widehat{\text{PopAge}}_i$ (default $(\alpha_{\text{dens}}, \alpha_{\text{age}}) = (0.65, 0.35)$) feeding into composite demand $D_i$, using `microzones[].pop_age_norm` or falling back to the parent region's `regions[].pop_age_index` when microzone `pop_age_norm` is omitted; when neither `pop_age_norm` nor `pop_age_index` is present, $\widehat{\text{Demog}}_i$ falls back cleanly to `pop_density_norm` ($\alpha_{\text{dens}} = 1.0, \alpha_{\text{age}} = 0.0$) per [02-spatial-and-demand-model.md](02-spatial-and-demand-model.md) §3.)*

### 3.2 `POST /plan` — Shift Planning & Fleet Sizing

**Request**:
```json
{
  "schema": 1,
  "instance_ref": "sao-paulo-night-shift-v1",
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
*(Inline `"instance": { ... }` is also accepted in place of `"instance_ref"`. `"busy_units"` is optional and defaults to `[]`; each element carries `unit_id`, `unit_type`, `incident_cell_id`, and `release_eta_min`, matching `BusyOnIncident` operational semantics from §3.3 / [05-dynamic-redeployment.md](05-dynamic-redeployment.md). Pre-committed busy units contribute zero preventive coverage, remain fixed/immovable during planning without consuming `max_units_pb` or satisfying `min_paired_units >= 2`, and count against `p_max` and `fleet_pool[unit_type]`. Requests where `len(busy_units) > p_max` or per-type busy counts exceed `fleet_pool` fail validation with HTTP `422`.)*

**Response**:
```json
{
  "schema": 1,
  "recommended_p": 18,
  "recommendation_basis": "sla_target_met",
  "elbow_p": 19,
  "summary_banner": "Recommended optimal fleet for this shift: 18 units (17 available at Base Points + 1 pre-committed busy; covers 86.2% of weighted risk at 4.7 min mean response; above 19 units, marginal gain drops below 0.8% per unit).",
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
  "meta": { "algo": "ils", "seed": 1, "elapsed_ms": 42 }
}
```
*(In the response, `sizing_curve[].p`, `recommended_p`, and `recommended_allocation.p` report the **total shift fleet budget** $P = P_{\text{busy}} + P_{\text{avail}}$, starting at $P = \max(1, P_{\text{busy}})$. Above, with 1 busy unit `RP-09`, `p = 1` has zero available units and `0.0%` coverage, while `recommended_allocation.assignments` lists the $18 - 1 = 17$ available Base-Point placements — abbreviated above — alongside `RP-09` remaining committed on its incident.)*

### 3.3 `POST /rebalance` — Dynamic Mid-Shift Redeployment

**Request**:
```json
{
  "schema": 1,
  "instance_ref": "sao-paulo-night-shift-v1",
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
      "transit_minutes": 4.3,
      "reason": "Backfills high-exposure gap opened in 01º DP - Sé"
    }
  ],
  "metrics": {
    "pre_incident_coverage_pct": 86.2,
    "degraded_coverage_pct": 78.9,
    "post_rebalance_coverage_pct": 84.1,
    "hole_recovered_pct": 71.2,
    "units_moved": 1,
    "total_transit_minutes": 4.3
  },
  "meta": { "seed": 1, "elapsed_ms": 2 }
}
```

### 3.4 Error Envelope (`solver-api`)
All validation (`422 Unprocessable Entity`), not-found (`404`), and internal (`500`) responses use the uniform envelope required by [AGENTS.md](../AGENTS.md):
```json
{
  "error": {
    "code": "DOCTRINE_VIOLATION",
    "message": "Base point pb_id=14 (HighArmedRisk) requires min_paired_units >= 2 for TacticalUnit, got 1."
  }
}
```

---

## 4. Named UI Operational Presets (Frontend Guardrail)

Instead of overwhelming judges with 10 raw mathematical sliders, the UI presents **3 named operational profiles** (`preset` field in `/plan` and `/rebalance`, with optional expert override in CLI/API):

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

### Operational Meaning for Judges
- **Stable / Low Movement**: Prioritizes territorial continuity and neighborhood familiarity; moves at most 1 nearby unit within 5 minutes and only when a major coverage hole opens.
- **Balanced (Default)**: Standard shift profile balancing hotspot deterrence, district equity, and selective 1–2 unit backfills within 8 minutes.
- **Maximum Response**: High-alert surge profile (e.g., major event night or peak Friday robbery window) prioritizing commercial/transit circulation corridors, tighter response times, and aggressive gap recovery.
- **Anti-Churn Move-Cost Discipline Across All Presets**: Every preset explicitly penalizes both per-minute transit downtime ($\lambda_{\text{dist}} \cdot t_{\text{pb}}$) and fixed per-unit dispatch friction ($\lambda_{\text{switch}}$) alongside hard bounds ($K_{\max}, T_{\text{reposition}}^{\max}, \tau_{\text{gain}}$). Consequently, `/rebalance` never needlessly dislodges the entire fleet—even under `max_response`, units move only when expected risk recovery strictly outweighs transit loss and switching cost (see [05-dynamic-redeployment.md](05-dynamic-redeployment.md) §3–4).

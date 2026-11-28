# 05 — Dynamic Mid-Shift Redeployment (`/rebalance`)

## 1. Operational Context: Dynamic Coverage Maintenance

A static shift plan (`POST /plan`) is optimal only until the first emergency calls arrive. Once the shift is underway, dispatching patrol units to active incidents removes them from preventive patrol and opens **coverage holes** (*buracos de cobertura*) in their home sectors—especially when units from Zone A are pulled across boundaries into Zone B.

At that moment, the optimization problem transitions from static facility location into **Dynamic Coverage Maintenance (Dynamic Redeployment)**, analogous to modern EMS ambulance and fire-service dispatch management. Crucially, both the risk exposed by an incident hole and the minutes required to reposition a backup unit depend on the **active time of day** (e.g., `18:30` evening gridlock vs. `02:30` overnight free-flow).

### 1.1 Time-Aware Context Resolution (`time_window` / `hour_of_day`)

`POST /rebalance` accepts optional `time_window` (catalog ID) and/or `hour_of_day` (`0..23`) parameters describing the live operational clock when an incident occurs:

- **Resolution precedence**: Explicit `time_window` $\to$ matching `TimeWindow` for `hour_of_day` $\to$ `instance.metadata.default_time_window` $\to$ unscaled `1.0x` baseline when `time_windows` is absent (rejecting unknown IDs, unmatched hours, or conflicting `(time_window, hour_of_day)` pairs with HTTP `422`; echoing the active window ID in `meta.time_window`).
- **Active-hour `ResolvedProblem` materialization**: Before evaluating moves, `solver-core` materializes `ResolvedProblem` for the resolved window $w$ ([06-engine-api-and-ui-presets.md](06-engine-api-and-ui-presets.md) §1.1), updating:
  1. **Active coverage holes**: microzone demand $D_i^{(w)}$ (from `by_time_window` `weighted_crimes` and `circulation_poi_norm` overrides), active `zone_tier` overrides, and congestion-scaled response probabilities $p_{ij,t}^{(w)}$.
  2. **Real active-hour reposition times**: Base-to-Base travel matrix $t_{\text{pb}}^{(w)}$ scaled by `car_travel_multiplier` (`StandardPatrol` / `TacticalUnit`) or `moto_travel_multiplier` (`MotoPatrol`), governing `max_reposition_minutes`, the transit penalty $\lambda_{\text{dist}}$, and reported `relocations[].transit_minutes`.

---

## 2. Fleet Unit State Machine

Every active shift unit $u \in U_{\text{shift}}$ is tracked in one of two operational states:

```mermaid
stateDiagram-v2
    [*] --> Available: Shift Roll-Call (POST /plan)
    Available --> BusyOnIncident: Dispatched to Incident\n(locks unit, preventive p_ij = 0)
    Available --> Available: Dynamic Rebalance Move\n(POST /rebalance: from_pb -> to_pb)
    BusyOnIncident --> Available: Incident Cleared / ETA Reached\n(unit becomes eligible at nearest PB)
```

### State Definitions

1. **`Available { current_pb: PbId }`** (*Disponível*):
   - Unit $u$ is actively patrolling around Base Point `current_pb`.
   - Contributes full preventive coverage $p_{i, \text{current\_pb}, \text{type}(u)}$ to surrounding microzones $i \in \mathcal{N}(\text{current\_pb})$.
   - Eligible decision variable in `/rebalance`: may either stay at `current_pb` ($x_u = x_u^{\text{curr}}$) or relocate to another doctrinally valid Base Point $x_u \in J$.

2. **`BusyOnIncident { incident_zone: CellId, release_eta_min: f32 }`** (*Em Ocorrência*):
   - Unit $u$ is committed to handling an active incident in `incident_zone` with expected remaining engagement duration `release_eta_min`.
   - Contributes **zero preventive coverage** ($p_{i, \cdot, u} = 0$ for all $i \in I$) because the crew is tied up on-scene and unavailable for immediate deterrent patrol or secondary dispatch.
   - **Locked**: Cannot be reassigned or moved by `/rebalance` until cleared.

> [!TIP]
> **Optional ETA Weighting Hook (Future Extension)**: While `release_eta_min` is preserved in the state payload primarily for UI timelines and dispatch auditability, `solver-core` can optionally tighten `min_gain_threshold` when all busy units have `release_eta_min <= 5.0 min` so units are never moved for an incident about to clear.

---

## 3. Preventing the "Ping-Pong Effect": Hysteresis Objective

If the backend simply re-ran static `/plan` from scratch over the remaining $|U_{\text{avail}}|$ units after every theft report, a single incident in Zona Sul could trigger a cascading chain reaction relocating 12 patrol cars across São Paulo. Crews would spend their shift driving between Base Points instead of patrolling, burning fuel and frustrating commanders.

To enforce **operational inertia (hysteresis)** and ensure rebalancing never needlessly dislodges the entire fleet, `/rebalance` minimizes active-window uncovered risk and regional inequity jointly with **explicit active-hour per-minute transit and fixed per-unit move costs** relative to current positions $x^{\text{curr}} = (x_u^{\text{curr}})_{u \in U_{\text{avail}}}$:

$$\min_{x \in \mathcal{X}_{\text{dyn}}^{(w)}(x^{\text{curr}})} \; J_{\text{rebal}}^{(w)}(x) := \underbrace{F_{\text{static}}^{(w)}(x)}_{\substack{\text{UncoveredRisk}^{(w)}(x) \\ + \text{EquityPenalty}^{(w)}(x)}} + \underbrace{\lambda_{\text{dist}} \sum_{u \in U_{\text{avail}}} t_{\text{pb}}^{(w)}\!\left(x_u^{\text{curr}}, x_u\right)}_{\substack{\text{active-hour fuel + transit time} \\ \text{out of preventive patrol}}} + \underbrace{\lambda_{\text{switch}} \sum_{u \in U_{\text{avail}}} \mathbb{I}\!\left(x_u \neq x_u^{\text{curr}}\right)}_{\substack{\text{fixed dispatch friction} \\ \text{of moving a crew}}}$$

### Term Roles & Dimensional Scaling
- **$F_{\text{static}}^{(w)}(x)$**: Evaluates uncovered composite demand $\sum_{i \in I} D_i^{(w)} (1 - C_i^{(w)}(x))$ plus regional equity penalties using **only** `Available` units (`BusyOnIncident` units contribute $0$), using the resolved `TimeWindow` $w$'s microzone demand overrides ($D_i^{(w)}$), active `zone_tier` rules, and congestion-scaled coverage effectiveness $p_{ij,t}^{(w)}$.
- **$t_{\text{pb}}^{(w)}(x_u^{\text{curr}}, x_u)$**: Active-hour road travel time in minutes from unit $u$'s current Base Point to candidate Base Point $x_u$, scaled by the active window's vehicle-class multiplier ($t_{\text{pb},\text{mode}(u)}^{\text{base}}(x_u^{\text{curr}}, x_u) \cdot m_{\text{travel}}(\text{type}(u), w)$, with $t_{\text{pb}}^{(w)}(j, j) = 0$).
- **$\lambda_{\text{dist}} \ge 0$**: Explicit per-minute transit penalty (scaled internally by mean active-window per-unit demand share $\bar{D}_u^{(w)} = D_{\text{total}}^{(w)} / \max(1, |U_{\text{shift}}|)$ so preset values remain dimensionless across small and large cities and across shifts). Directly prices lost preventive availability while a unit is stuck in active-hour traffic.
- **$\lambda_{\text{switch}} \ge 0$**: Explicit fixed move cost per relocated unit (also scaled by $\bar{D}_u^{(w)}$). Suppresses trivial 1–2 block micro-adjustments and prevents churning unaffected units even when $K_{\max} > 1$.

---

## 4. Three Hard Operational Constraints

Working in tandem with the explicit transit ($\lambda_{\text{dist}} \cdot t_{\text{pb}}^{(w)}$) and fixed move ($\lambda_{\text{switch}}$) costs in $J_{\text{rebal}}^{(w)}(x)$, `/rebalance` enforces three hard feasibility gates directly inside the search neighborhood $\mathcal{X}_{\text{dyn}}^{(w)}(x^{\text{curr}})$ so that rebalancing never dislodges the entire fleet:

### Constraint 1 — Movement Budget (`max_relocations`)
At most $K_{\max}$ available units may change Base Points in response to an event:

$$\sum_{u \in U_{\text{avail}}} \mathbb{I}\!\left(x_u \neq x_u^{\text{curr}}\right) \le \text{max\_relocations}$$

- **Typical value**: `2` or `3` units per rebalance trigger (`1`, `2`, or `4` across named presets in [06-engine-api-and-ui-presets.md](06-engine-api-and-ui-presets.md)).
- **Effect**: Guarantees dispatchers receive a concise, human-actionable radio directive (e.g., *"Move RP-104 from Praça da Árvore to Av. Jabaquara; move Moto-12 to Rua Vergueiro"*) rather than a fleet-wide shuffle, while $\lambda_{\text{switch}}$ ensures even that small budget is only used when each move yields net gain above its fixed dispatch cost.

### Constraint 2 — Maximum Reposition Radius (`max_reposition_minutes`)
No available unit may drive longer than $T_{\text{reposition}}^{\max}$ **active-hour congested minutes** solely to backfill temporary preventive coverage:

$$\forall u \in U_{\text{avail}}: \quad x_u \neq x_u^{\text{curr}} \implies t_{\text{pb}}^{(w)}\!\left(x_u^{\text{curr}}, x_u\right) \le \text{max\_reposition\_minutes}$$

- **Typical value**: `8.0` minutes (`5.0` min in *Stable / Low Movement*, `12.0` min in *Maximum Response*).
- **Time-aware traffic discipline**: Because $t_{\text{pb}}^{(w)}$ uses the active window's `car_travel_multiplier` and `moto_travel_multiplier`, a cross-sector `StandardPatrol` transfer taking `6.0 min` overnight stretches to `9.3 min` during `evening_rush` (`1.55x`) and is automatically blocked by an `8.0 min` cap—preventing cruisers from wasting half a shift in rush-hour gridlock—while a nearby `MotoPatrol` (`1.20x`, `7.2 min`) remains eligible. All emitted `relocations[].transit_minutes` and `total_transit_minutes` report this active-hour $t_{\text{pb}}^{(w)}$.
- **Computational bonus**: Pre-filtering candidate targets per unit $u$ to $\mathcal{R}^{(w)}(u) = \{ j \in J : t_{\text{pb}}^{(w)}(x_u^{\text{curr}}, j) \le \text{max\_reposition\_minutes} \land \text{type}(u) \in \text{allowed}_w[j] \}$ shrinks each unit's search domain from $|J| \approx 1{,}000$ down to ~15–30 nearby Base Points.

### Constraint 3 — Hysteresis Gain Trigger (`min_gain_threshold`)
Before committing any movement, let $x^{\text{curr}}$ be the zero-move baseline (all `Available` units remain where they are) and $x^*$ be the best candidate found subject to Constraints 1 & 2. Define the fraction of total active-window city demand risk recovered by $x^*$:

$$\Delta \text{PctRiskRecovered} = 100 \times \frac{\text{UncoveredRisk}^{(w)}(x^{\text{curr}}) - \text{UncoveredRisk}^{(w)}(x^*)}{D_{\text{total}}^{(w)}}$$

And define the fraction of the newly opened **incident coverage hole** recovered (when `prior_uncovered_risk` before the incident is supplied or computed from the pre-incident positions of busy units under the same window $w$):

$$\text{PctHoleRecovered} = 100 \times \frac{\text{UncoveredRisk}^{(w)}(x^{\text{curr}}) - \text{UncoveredRisk}^{(w)}(x^*)}{\max\!\left(\varepsilon, \; \text{UncoveredRisk}^{(w)}(x^{\text{curr}}) - \text{UncoveredRisk}^{(w)}(x^{\text{pre\_incident}})\right)}$$

If **either**:
1. Net hysteresis objective does not strictly improve ($J_{\text{rebal}}^{(w)}(x^*) \ge J_{\text{rebal}}^{(w)}(x^{\text{curr}})$—meaning coverage/equity gains fail to outweigh the active-hour transit $\lambda_{\text{dist}}$ and fixed move $\lambda_{\text{switch}}$ costs), **or**
2. $\Delta \text{PctRiskRecovered} < \text{min\_gain\_threshold\_pct}$ (e.g., `< 0.7%` citywide risk in `balanced`, or hole already buffered by an overlapping backup unit),

then the solver **rejects all moves** and returns $x^{\text{curr}}$ (`rebalance_triggered: false`, `relocations: []`, `total_transit_minutes: 0.0`).

---

## 5. Doctrinal Safety Invariants During Redeployment

Every `/rebalance` output must preserve all static policing doctrine invariants from [03-operational-doctrine.md](03-operational-doctrine.md) under the active `TimeWindow`'s resolved `zone_tier` rules:

1. **No Orphaned Tactical Units in `HighArmedRisk`**:
   - If two `TacticalUnit` squads are stationed at an interior `HighArmedRisk` Base Point $j$ (`min_paired_units == 2`) and **one** of them transitions to `BusyOnIncident` elsewhere, the remaining lone `TacticalUnit` violates `min_paired_units >= 2`!
   - **Mandatory Safety Rule**: Before optimizing coverage holes, `/rebalance` checks whether any `Available` tactical unit has been left isolated inside a `HighArmedRisk` interior PB. If so, either pairing it with another reachable `Available` tactical unit or withdrawing it to an eligible perimeter/urban PB is treated as a **mandatory safety move** (exempt from `min_gain_threshold`).
   - Conversely, `/rebalance` may never pull 1 of 2 paired `Available` tactical units out of a `HighArmedRisk` PB while leaving its partner behind alone.
2. **Capacity Caps (`max_units_pb`)**:
   - `BusyOnIncident` units are physically at their incident scene, not occupying stand curb capacity at their previous Base Point, so `max_units_pb[j]` counts currently `Available` units assigned to $j$.
3. **Time-Window Doctrinal Escalations (`by_time_window.zone_tier`)**:
   - If the active `TimeWindow` escalates a microzone/interior Base Point to `RestrictedRoad` or `HighArmedRisk` (e.g., transitioning into `late_night`), `ResolvedProblem` enforces the stricter `allowed_unit_types_w[j]` and `min_paired_units_w[j]` constraints—treating withdrawal or pairing of any now-ineligible `Available` unit as a mandatory safety relocation.

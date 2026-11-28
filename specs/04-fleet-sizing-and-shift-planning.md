# 04 — Shift Planning & Optimal Fleet Sizing ($P^*$)

## 1. Operational Goal: Answering "How Many Units Should We Field?"

Traditional MCLP solvers require commanders to guess a fixed fleet size $P$ ahead of time. In practice, operational leadership faces two tightly coupled shift-planning questions:

1. **Sizing ($P^*$)**: *Given tonight's expected demand surface, how many patrol units do we actually need on the street before additional cars hit diminishing returns—or what minimum fleet is required to meet our response SLA and district equity floors?*
2. **Positioning ($x^*$)**: *Exactly which Base Points (*Pontos-Base*) should each unit occupy at shift roll-call?*

Because PatrolOpt eliminates multi-scenario matrices in favor of $O(|\mathcal{N}(j)|)$ scalar evaluations in Rust, `solver-core` solves the entire fleet-sizing frontier $P = \max(1, P_{\text{busy}}) \dots P_{\max}$ in **under $100\text{ ms}$** and combines two complementary sizing methodologies.

---

## 2. Fleet Roster, Composition Schedule & Pre-Committed Busy Assets

A shift planning request specifies an upper total shift fleet bound $P_{\max}$ (e.g., `30` or `50` units), how unit types are drawn as $P$ grows, and an optional list of pre-committed **busy assets** (`busy_units`):

1. **Garage Pool + Doctrinal Priority Schedule (Default)**:
   - Input specifies available garage counts per class: `(max_standard, max_moto, max_tactical)` with $P_{\max} \le \text{sum}(\text{pool})$, or an ordered/ratio roster (e.g., baseline `70% StandardPatrol`, `20% MotoPatrol`, `10% TacticalUnit` deployed in pairs).
   - At each step $P$, the solver selects up to $P_{\text{avail}} = P - P_{\text{busy}}$ deployable units from the remaining available pool $\text{avail\_pool}[t] = \text{fleet\_pool}[t] - n_{\text{busy}}(t)$ (or follows the shift's fixed roster template), ensuring `TacticalUnit` assignments into `HighArmedRisk` Base Points always allocate in valid pairs (`min_paired_units >= 2`).
2. **Homogeneous Baseline Mode**:
   - All $P_{\text{avail}}$ deployable units placed at Base Points are `StandardPatrol` (useful for fast baseline benchmarking and simplified single-curve comparisons), while any pre-committed `busy_units` retain their actual `unit_type` and budget consumption.

### 2.1 Pre-Committed Busy Assets (`busy_units`)
At shift handover or mid-shift re-planning, part of the shift's roster may already be engaged on active incidents. `POST /plan` therefore accepts an optional `busy_units` array (default `[]`) whose entries match the `BusyOnIncident` state semantics in [05-dynamic-redeployment.md](05-dynamic-redeployment.md):

- **Zero Preventive Coverage**: Every unit $u \in U_{\text{busy}}$ contributes $p_{i, \cdot, u} = 0$ across all microzones $i \in I$—it adds nothing to cumulative coverage $C_i(x)$, regional coverage $c_r(x)$, or mean response time $\overline{T}_{\text{resp}}(x)$.
- **Fixed & Immovable During Planning**: Busy units stay locked on their active incidents (`incident_cell_id`, `release_eta_min`). `POST /plan` never places them at Base Points, relocates them, charges Base-Point curb capacity `max_units_pb[j]` for them, or counts them toward `min_paired_units >= 2` tactical pairing in `HighArmedRisk`.
- **Counted Against the Shift Fleet Budget**: Let $P_{\text{busy}} = |U_{\text{busy}}|$ and $n_{\text{busy}}(t)$ be the count of busy units of `UnitType` $t$.
  - Total shift fleet size is $P = P_{\text{busy}} + P_{\text{avail}}$, where $P_{\text{avail}}$ is the count of remaining **available** units assigned to Base Points.
  - Requests must satisfy $P_{\text{busy}} \le P_{\max}$ and (when `fleet_pool` is given) $n_{\text{busy}}(t) \le \text{fleet\_pool}[t]$ for every `UnitType` $t$; otherwise `solver-api` rejects the request with `422 Unprocessable Entity` (`INVALID_FLEET_BUDGET` / `FLEET_POOL_EXCEEDED`).
  - The sizing sweep spans $P \in \{\max(1, P_{\text{busy}}) \dots P_{\max}\}$ ($P_{\text{avail}} \in \{0 \dots P_{\max} - P_{\text{busy}}\}$). When $P_{\text{busy}} > 0$, the baseline point $P = P_{\text{busy}}$ has $P_{\text{avail}} = 0$ Base-Point placements (`pct_risk_covered = 0.0`).

---

## 3. Methodology A — Marginal Cost-Benefit Optimization

When per-shift operational unit costs can be expressed on a common value scale alongside uncovered risk, optimal fleet size minimizes total societal risk plus shift deployment cost (summing over both fixed pre-committed busy units and newly positioned available units):

$$\min_{P \in \{P_{\text{busy}} \dots P_{\max}\}, \; x \in \mathcal{X}(P - P_{\text{busy}})} \; \underbrace{F_{\text{static}}(x)}_{\text{UncoveredRisk}(x) + \text{EquityPenalty}(x)} + \mu_{\text{cost}} \left(\sum_{u \in U_{\text{busy}}} C_{\text{unit}}\!\left(\text{type}(u)\right) + \sum_{u \in U_{\text{avail}}(x)} C_{\text{unit}}\!\left(\text{type}(u)\right)\right)$$

- $C_{\text{unit}}(t) > 0$: Relative per-shift operating cost of fielding one unit of type $t$ (fuel + crew wage-hours + vehicle maintenance/depreciation; see [03-operational-doctrine.md](03-operational-doctrine.md)).
- $\mu_{\text{cost}} > 0$: Trade-off scalar converting normalized unit-cost units into composite-demand risk units.
- **Marginal Stopping Interpretation**: Because busy units are fixed sunk commitments ($p_{i,\cdot,u}=0$) whose cost is constant across $P \ge P_{\text{busy}}$, adding the $P$-th shift unit (i.e., the $(P - P_{\text{busy}})$-th available unit $t_P$ at a Base Point) is economically justified if and only if the marginal drop in risk-plus-inequity exceeds its deployment cost:
  $$F_{\text{static}}\!\left(x^{(P-1)}\right) - F_{\text{static}}\!\left(x^{(P)}\right) > \mu_{\text{cost}} \cdot C_{\text{unit}}(t_P)$$

---

## 4. Methodology B — Efficiency Frontier ("Elbow Curve") + SLA Target

For public-security decision-makers and hackathon judges, visualizing the complete Pareto trade-off curve and pinpointing the **diminishing-returns inflection point ("elbow")** alongside **SLA compliance** is far more transparent than a single opaque cost scalar $\mu_{\text{cost}}$.

```mermaid
flowchart LR
    G["1. Constructive Greedy Pass\n(Builds warm seeds P = max(1,P_busy)..P_max\nin ~1-2 ms)"] --> LS["2. Warm-Started Local Search / ILS\n(Polishes each P on scalar\nuncovered[i] state in < 80 ms)"]
    LS --> MONO["3. Monotonicity & Metrics Pass\n(% Risk Covered, Mean Resp Time,\nWorst-Region %, Marginal Δ%)"]
    MONO --> REC["4. P* Selector\n(SLA Gate + Diminishing-Returns\nElbow Detector)"]
```

### 4.1 Metrics Emitted for Every $P \in \{\max(1, P_{\text{busy}}) \dots P_{\max}\}$
Each point on the sizing curve returns:
- `p`: Total shift fleet units $P = P_{\text{busy}} + P_{\text{avail}}$ (counting pre-committed `busy_units` against the shift fleet budget alongside the $P_{\text{avail}}$ units positioned at Base Points).
- `unit_counts`: Breakdown `{ standard_patrol, moto_patrol, tactical_unit }` across the shift fleet (where `busy_units` consume budget without occupying Base Points).
- `pct_risk_covered`: $100 \times \left(1 - \frac{\text{UncoveredRisk}(x^{(P)})}{D_{\text{total}}}\right) \in [0, 100]$, evaluated strictly over the $P_{\text{avail}}$ available units at Base Points (`0.0` at $P = P_{\text{busy}}$ when $P_{\text{busy}} > 0$).
- `marginal_risk_gain_pct`: $\text{PctRiskCovered}(P) - \text{PctRiskCovered}(P - 1)$ (where $\text{PctRiskCovered}(P_{\text{busy}}) = 0$, and `0.0` at $P = P_{\text{busy}}$ when $P_{\text{busy}} > 0$).
- `mean_response_time_min`: Demand-weighted average road travel time $\overline{T}_{\text{resp}}(x^{(P)})$ over available Base-Point units (capped at $T_{\text{pen}}$ when $P_{\text{avail}} = 0$).
- `worst_region_coverage_pct`: $100 \times \min_{r \in R} c_r(x^{(P)})$.
- `equity_floors_met`: Boolean indicating whether $\forall r \in R, \; c_r(x^{(P)}) \ge f_r$.
- `sla_met`: Boolean indicating simultaneous satisfaction of citywide coverage, mean response time, and regional equity floors.

### 4.2 Automatic $P^*$ Recommendation Rule
Given configured targets `(sla_min_coverage_pct, sla_max_response_min, elbow_min_marginal_gain_pct)`:

1. **Primary SLA Gate ($P_{\text{SLA}}^*$)**:
   Identify the smallest total shift fleet size $P \in \{\max(1, P_{\text{busy}}) \dots P_{\max}\}$ satisfying all three operational guarantees:
   $$\text{PctRiskCovered}(P) \ge \text{sla\_min\_coverage\_pct} \quad \land \quad \overline{T}_{\text{resp}}(P) \le \text{sla\_max\_response\_min} \quad \land \quad \text{EquityCompliant}(x^{(P)})$$
   *(Default targets in `balanced` preset: $\ge 85.0\%$ weighted risk covered, $\le 5.0\text{ min}$ mean response time, regional floors $f_r$ met.)*

2. **Diminishing-Returns Inflection / Elbow Point ($P_{\text{elbow}}^*$)**:
   Using a 2-step forward moving window (over $P > P_{\text{busy}}$ when $P_{\max} > P_{\text{busy}}$) to ignore discrete pairing steps (such as atomic 2-unit `TacticalUnit` additions), find the smallest $P$ where marginal gain per unit falls strictly below $\epsilon_{\text{elbow}}$ (default `0.8%`–`1.0%` per additional unit):
   $$\frac{\text{PctRiskCovered}(\min(P+2, P_{\max})) - \text{PctRiskCovered}(P)}{\min(P+2, P_{\max}) - P} < \epsilon_{\text{elbow}}$$

3. **Unified Recommendation Policy**:
   - If $P_{\text{SLA}}^*$ exists within $[\max(1, P_{\text{busy}}), P_{\max}]$:
     - Recommend $P^* = P_{\text{SLA}}^*$ with `recommendation_basis = "sla_target_met"` (and also annotate $P_{\text{elbow}}^*$ on the chart so commanders see both the minimum SLA fleet and the point of diminishing returns).
   - If $P_{\max}$ cannot reach the strict SLA target (e.g., tight budget or heavy `busy_units` commitment):
     - Recommend $P^* = P_{\text{elbow}}^*$ (capped at $P_{\max}$; or $P_{\max}$ with `0.0%` coverage if $P_{\text{busy}} = P_{\max}$) with `recommendation_basis = "diminishing_returns_elbow"` and `sla_met = false`, explicitly reporting the coverage/regional shortfall.

4. **Deployment Policy — use the whole fleet (supersedes item 3 for the returned allocation)**:
   The vehicles already exist, so the allocation deploys every deployable unit — $\min(P_{\max} - P_{\text{busy}}, \sum_k \text{available\_units}_k)$, with per-type counts from `unit_catalog[].available_units` or the request `fleet_pool` — as long as a feasible placement still adds demand-weighted coverage.
   - `recommendation_basis = "full_fleet_deployed"`: every deployable unit is placed.
   - `recommendation_basis = "coverage_saturated"`: units remain unplaced because no feasible placement adds coverage, or doctrine / site / region caps / pairing block it (`meta.unplaced_units`, `meta.unplaced_reason`).
   - $P_{\text{elbow}}^*$ (`elbow_p`) and the smallest SLA-meeting fleet (`meta.min_p_meeting_sla`) stay on the response as sizing information, not as the deployment size.

### 4.3 Judge-Ready Explanation Payload
`POST /plan` formats structured numbers alongside a concise human-readable summary string ready for UI callout cards, e.g.:

> *"Recommended optimal fleet for this shift: **18 units** (17 available at Base Points + 1 pre-committed busy; covers **86.2%** of weighted risk at **4.7 min** mean response time across all sectors; above 18 units, marginal gain drops below **0.8%** per additional unit)."*

---

## 5. Warm-Start Monotonicity Invariant

Independent randomized heuristic runs at $P$ and $P+1$ could occasionally produce slight non-monotonicity ($\text{UncoveredRisk}(P+1) > \text{UncoveredRisk}(P)$) if $P+1$ gets trapped in an inferior local minimum.

To guarantee a clean, physically coherent frontier curve:
1. **Forward Seeding**: Start at $x^{(P_{\text{busy}})} = \emptyset$ (when $P_{\text{busy}} > 0$) and initialize search at each step $P > P_{\text{busy}}$ from the polished allocation $x^{(P-1)}$ plus the best feasible greedy insertion from $\text{avail\_pool}$ (or atomic 2-unit tactical pair insertion).
2. **Backward / Envelope Polishing**: If any $x^{(P+1)}$ ever yields worse `F_static` than $x^{(P)}$ augmented with the single best non-violating unit addition, replace $x^{(P+1)}$ with that polished augmentation. Thus `PctRiskCovered(P)` is guaranteed monotonically non-decreasing across $P = \max(1, P_{\text{busy}}) \dots P_{\max}$.

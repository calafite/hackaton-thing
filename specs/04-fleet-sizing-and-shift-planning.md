# 04 — Shift Planning & Optimal Fleet Sizing ($P^*$)

## 1. Operational Goal: Answering "How Many Units Should We Field?"

Traditional MCLP solvers require commanders to guess a fixed fleet size $P$ ahead of time. In practice, operational leadership faces two tightly coupled shift-planning questions:

1. **Sizing ($P^*$)**: *Given tonight's expected demand surface, how many patrol units do we actually need on the street before additional cars hit diminishing returns—or what minimum fleet is required to meet our response SLA and district equity floors?*
2. **Positioning ($x^*$)**: *Exactly which Base Points (*Pontos-Base*) should each unit occupy at shift roll-call?*

Because PatrolOpt eliminates multi-scenario matrices in favor of $O(|\mathcal{N}(j)|)$ scalar evaluations in Rust, `solver-core` solves the entire fleet-sizing frontier $P = 1 \dots P_{\max}$ in **under $100\text{ ms}$** and combines two complementary sizing methodologies.

---

## 2. Fleet Roster & Unit Composition Schedule

A shift planning request specifies an upper fleet bound $P_{\max}$ (e.g., `30` or `50` units) and how unit types are drawn as $P$ grows:

1. **Garage Pool + Doctrinal Priority Schedule (Default)**:
   - Input specifies available garage counts per class: `(max_standard, max_moto, max_tactical)` with $P_{\max} \le \text{sum}(\text{pool})$, or an ordered/ratio roster (e.g., baseline `70% StandardPatrol`, `20% MotoPatrol`, `10% TacticalUnit` deployed in pairs).
   - At each step $P$, the solver selects up to $P$ units from the available pool (or follows the shift's fixed roster template), ensuring `TacticalUnit` assignments into `HighArmedRisk` Base Points always allocate in valid pairs (`min_paired_units >= 2`).
2. **Homogeneous Baseline Mode**:
   - All $P$ units are `StandardPatrol` (useful for fast baseline benchmarking and simplified single-curve comparisons).

---

## 3. Methodology A — Marginal Cost-Benefit Optimization

When per-shift operational unit costs can be expressed on a common value scale alongside uncovered risk, optimal fleet size minimizes total societal risk plus deployment cost:

$$\min_{P \in \{0 \dots P_{\max}\}, \; x \in \mathcal{X}(P)} \; \underbrace{F_{\text{static}}(x)}_{\text{UncoveredRisk}(x) + \text{EquityPenalty}(x)} + \mu_{\text{cost}} \sum_{u=1}^{P} C_{\text{unit}}\!\left(\text{type}(u)\right)$$

- $C_{\text{unit}}(t) > 0$: Relative per-shift operating cost of fielding one unit of type $t$ (fuel + crew wage-hours + vehicle maintenance/depreciation; see [03-operational-doctrine.md](03-operational-doctrine.md)).
- $\mu_{\text{cost}} > 0$: Trade-off scalar converting normalized unit-cost units into composite-demand risk units.
- **Marginal Stopping Interpretation**: Adding unit $P$ is economically justified if and only if the marginal drop in risk-plus-inequity exceeds its deployment cost:
  $$F_{\text{static}}\!\left(x^{(P-1)}\right) - F_{\text{static}}\!\left(x^{(P)}\right) > \mu_{\text{cost}} \cdot C_{\text{unit}}(t_P)$$

---

## 4. Methodology B — Efficiency Frontier ("Elbow Curve") + SLA Target

For public-security decision-makers and hackathon judges, visualizing the complete Pareto trade-off curve and pinpointing the **diminishing-returns inflection point ("elbow")** alongside **SLA compliance** is far more transparent than a single opaque cost scalar $\mu_{\text{cost}}$.

```mermaid
flowchart LR
    G["1. Constructive Greedy Pass\n(Builds warm seeds P = 1..P_max\nin ~1-2 ms)"] --> LS["2. Warm-Started Local Search / ILS\n(Polishes each P on scalar\nuncovered[i] state in < 80 ms)"]
    LS --> MONO["3. Monotonicity & Metrics Pass\n(% Risk Covered, Mean Resp Time,\nWorst-Region %, Marginal Δ%)"]
    MONO --> REC["4. P* Selector\n(SLA Gate + Diminishing-Returns\nElbow Detector)"]
```

### 4.1 Metrics Emitted for Every $P \in \{1 \dots P_{\max}\}$
Each point on the sizing curve returns:
- `p`: Total deployed units $P$.
- `unit_counts`: Breakdown `{ standard_patrol, moto_patrol, tactical_unit }`.
- `pct_risk_covered`: $100 \times \left(1 - \frac{\text{UncoveredRisk}(x^{(P)})}{D_{\text{total}}}\right) \in [0, 100]$.
- `marginal_risk_gain_pct`: $\text{PctRiskCovered}(P) - \text{PctRiskCovered}(P - 1)$ (where $\text{PctRiskCovered}(0) = 0$).
- `mean_response_time_min`: Demand-weighted average road travel time $\overline{T}_{\text{resp}}(x^{(P)})$.
- `worst_region_coverage_pct`: $100 \times \min_{r \in R} c_r(x^{(P)})$.
- `equity_floors_met`: Boolean indicating whether $\forall r \in R, \; c_r(x^{(P)}) \ge f_r$.
- `sla_met`: Boolean indicating simultaneous satisfaction of citywide coverage, mean response time, and regional equity floors.

### 4.2 Automatic $P^*$ Recommendation Rule
Given configured targets `(sla_min_coverage_pct, sla_max_response_min, elbow_min_marginal_gain_pct)`:

1. **Primary SLA Gate ($P_{\text{SLA}}^*$)**:
   Identify the smallest fleet size $P \in \{1 \dots P_{\max}\}$ satisfying all three operational guarantees:
   $$\text{PctRiskCovered}(P) \ge \text{sla\_min\_coverage\_pct} \quad \land \quad \overline{T}_{\text{resp}}(P) \le \text{sla\_max\_response\_min} \quad \land \quad \text{EquityCompliant}(x^{(P)})$$
   *(Default targets in `balanced` preset: $\ge 85.0\%$ weighted risk covered, $\le 5.0\text{ min}$ mean response time, regional floors $f_r$ met.)*

2. **Diminishing-Returns Inflection / Elbow Point ($P_{\text{elbow}}^*$)**:
   Using a 2-step forward moving window to ignore discrete pairing steps (such as atomic 2-unit `TacticalUnit` additions), find the smallest $P$ where marginal gain per unit falls strictly below $\epsilon_{\text{elbow}}$ (default `0.8%`–`1.0%` per additional unit):
   $$\frac{\text{PctRiskCovered}(\min(P+2, P_{\max})) - \text{PctRiskCovered}(P)}{\min(P+2, P_{\max}) - P} < \epsilon_{\text{elbow}}$$

3. **Unified Recommendation Policy**:
   - If $P_{\text{SLA}}^*$ exists within $[1, P_{\max}]$:
     - Recommend $P^* = P_{\text{SLA}}^*$ with `recommendation_basis = "sla_target_met"` (and also annotate $P_{\text{elbow}}^*$ on the chart so commanders see both the minimum SLA fleet and the point of diminishing returns).
   - If $P_{\max}$ cannot reach the strict SLA target (e.g., tight budget scenario):
     - Recommend $P^* = P_{\text{elbow}}^*$ (capped at $P_{\max}$) with `recommendation_basis = "diminishing_returns_elbow"` and `sla_met = false`, explicitly reporting the coverage/regional shortfall.

### 4.3 Judge-Ready Explanation Payload
`POST /plan` formats structured numbers alongside a concise human-readable summary string ready for UI callout cards, e.g.:

> *"Recommended optimal fleet for this shift: **18 units** (covers **86.2%** of weighted risk at **4.7 min** mean response time across all sectors; above 18 units, marginal gain drops below **0.8%** per additional unit)."*

---

## 5. Warm-Start Monotonicity Invariant

Independent randomized heuristic runs at $P$ and $P+1$ could occasionally produce slight non-monotonicity ($\text{UncoveredRisk}(P+1) > \text{UncoveredRisk}(P)$) if $P+1$ gets trapped in an inferior local minimum.

To guarantee a clean, physically coherent frontier curve:
1. **Forward Seeding**: Initialize search at $P$ from the polished allocation $x^{(P-1)}$ plus the best feasible greedy insertion (or atomic 2-unit tactical pair insertion).
2. **Backward / Envelope Polishing**: If any $x^{(P+1)}$ ever yields worse `F_static` than $x^{(P)}$ augmented with the single best non-violating unit addition, replace $x^{(P+1)}$ with that polished augmentation. Thus `PctRiskCovered(P)` is guaranteed monotonically non-decreasing across $P = 1 \dots P_{\max}$.

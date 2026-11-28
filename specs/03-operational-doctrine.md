# 03 — Policing Doctrine, Unit Types & Territorial Equity

## 1. Zone Accessibility & Risk Tiers (`ZoneTier`)

Every demand microzone $i \in I$ and candidate Base Point $j \in J$ carries an operational classification `ZoneTier` computed during ETL from **both macro-polygon / sector overlays and local microzone / Base-Point geometry**:

| `ZoneTier` | Portuguese Term | Physical & Operational Characteristics | ETL Classification Rules (São Paulo) |
|---|---|---|---|
| `RegularUrban` | *Urbana Regular* | Paved carriageways ($\ge 5\text{ m}$ width), normal two-way or arterial circulation, standard patrol protocols. | Default tier for standard OSM `primary` / `secondary` / `tertiary` / `residential` streets outside restricted macro-polygons/sectors. |
| `RestrictedRoad` | *Restrita Viária* | Narrow alleys (*vielas*), pedestrian stairways (*escadarias*), unpaved lanes, or steep hillside grades ($> 18\%$) where 4-wheeled patrol cars cannot maneuver or turn around safely. | **Macro**: GeoSampa steep-slope or precarious-settlement sector polygons; **Micro/PB**: OSM `highway IN ('living_street', 'alley', 'pedestrian', 'steps', 'path')` or steep street segments. |
| `HighArmedRisk` | *Alto Risco Armado* | Areas with documented armed-group presence or severe ambush hazard where policing doctrine prohibits stationing conventional or solo units inside the interior. | **Macro**: Configurable public-security intelligence enclave polygons or sector-level restrictions (`etl/sources/synthetic.py` seeded polygons); **Micro/PB**: Localized high-risk street/hex overlays. |

### 1.1 Two-Level Tier Resolution (Macro-Polygon/Sector + Microzone/PB)
Along the strict severity order `RegularUrban < RestrictedRoad < HighArmedRisk`:
- **Interior inheritance**: Every microzone $i \in I$ and every interior Base Point $j \in J$ (`is_perimeter_access == false`) resolves to the most restrictive applicable tier across its enclosing macro-polygon/sector and local street/cell overlay:
  $$\text{zone\_tier}[i] = \max\!\left(\text{tier}_{\text{macro}}(i),\; \text{tier}_{\text{local}}(i)\right), \qquad \text{zone\_tier}[j] = \max\!\left(\text{tier}_{\text{macro}}(j),\; \text{tier}_{\text{local}}(j)\right)$$
  Consequently, a wider paved street running inside a `HighArmedRisk` enclave or `RestrictedRoad` sector still inherits the macro restriction and blocks unsafe interior deployment.
- **Perimeter boundary preservation**: Candidate Base Points positioned on navigable bordering arterials or entry/exit throats (`is_perimeter_access == true` and `car_passable == true`) remain eligible for perimeter containment without being pruned by the adjacent interior polygon/sector tier.

---

## 2. MVP Unit Type Catalog (`UnitType`)

In accordance with Guardrail 1 ([01-architecture-and-scope.md](01-architecture-and-scope.md)), PatrolOpt models **3 archetypal unit types**:

| `UnitType` | Brazilian Equivalent | Rel. Cost $C_{\text{unit}}$ | Allowed Interior `ZoneTier`s | Min Pairing (`min_paired_units`) | Operational Profile |
|---|---|---|---|---|---|
| `StandardPatrol` | *Radiopatrulha (RP)* | `1.0` | `RegularUrban` | `1` | Conventional 4-wheeled patrol vehicle; high visible deterrence on urban arterials and enclave perimeters. |
| `MotoPatrol` | *Motopatrulha (ROCAM)* | `0.65` *(per pair/slot)* | `RegularUrban`, `RestrictedRoad` | `1` *(1 tactical moto team)* | Faster urban filtering in congested corridors ($\alpha_{\text{moto}} \approx 0.80$ travel-time factor) and physical access into `RestrictedRoad` alleys. |
| `TacticalUnit` | *Força Tática / BAEP / ROTA* | `2.2` | `RegularUrban`, `RestrictedRoad` *(car-passable spines)*, `HighArmedRisk` | **`2` inside `HighArmedRisk`** (`1` elsewhere) | Reinforced/armored heavy squad capable of operating inside `HighArmedRisk` zones only when deployed with mutual tactical backup. |

> [!NOTE]
> In `solver-core`, a `MotoPatrol` decision unit represents an indivisible operational motorcycle patrol element (e.g., a standard ROCAM duo riding together as one dispatchable callsign), whereas `TacticalUnit` inside `HighArmedRisk` enforces `min_paired_units >= 2` distinct tactical vehicle callsigns co-located at the same Base Point (or within mutual-support range $\le T_{\text{pair}}$, defaulted cleanly to co-location or adjacent PB within `1.5 min`).

---

## 3. Perimeter Containment Doctrine (vs. Naive Interior Entry)

Rather than leaving `HighArmedRisk` or `RestrictedRoad` microzones and macro-sectors completely unaddressed or recklessly sending a `StandardPatrol` car into an unsafe interior, PatrolOpt models **Perimeter Containment** alongside explicit interior exclusion:

```mermaid
flowchart TD
    subgraph Enclave["Restricted Macro-Polygon / Sector (HighArmedRisk or RestrictedRoad)"]
        I_INT["Interior Demand Hexes (D_i > 0)"]
        PB_INT["Interior Base Point j_int\nHighArmedRisk: [TacticalUnit] (paired >= 2)\nRestrictedRoad: [MotoPatrol] (+ Tactical if car_passable)"]
    end

    subgraph Perimeter["Surrounding RegularUrban Ring"]
        PB_PER1["Perimeter Throat PB j_p1\n(Arterial Entry / Escape Route)\nallowed: [StandardPatrol, MotoPatrol, TacticalUnit]"]
        PB_PER2["Perimeter Throat PB j_p2\n(Viaduct / Access Corridor)\nallowed: [StandardPatrol, MotoPatrol, TacticalUnit]"]
        I_EXT["Adjacent Urban Hexes"]
    end

    PB_PER1 -- "Covers adjacent urban cells\n+ partial perimeter deterrence" --> I_EXT
    PB_PER1 -. "Attenuated perimeter reach\ninto border hexes only" .-> I_INT
    PB_PER2 -- "Covers escape corridor" --> I_EXT
    PB_INT -- "Full interior coverage ONLY by\ndoctrinally eligible interior units" --> I_INT
```

### Formal Eligibility & Pairing Constraints

1. **Base Point Eligibility (`allowed_unit_types`)**:
   Each Base Point $j \in J$ exposes a bitmask `allowed_unit_types[j]` derived from its resolved `zone_tier[j]` (macro-polygon/sector + local geometry) and `is_perimeter_access[j]`. Every unit $u$ assigned to $x_u = j$ must satisfy:
   $$\text{type}(u) \in \text{allowed\_unit\_types}[j]$$
   - `RegularUrban` (outside restricted polygons/sectors): `{StandardPatrol, MotoPatrol, TacticalUnit}`.
   - `RestrictedRoad` interior (`is_perimeter_access == false`): `{MotoPatrol}` only (plus `TacticalUnit` only if `car_passable == true`); `StandardPatrol` is excluded.
   - `HighArmedRisk` interior (`is_perimeter_access == false`): `{TacticalUnit}` only; both `StandardPatrol` and `MotoPatrol` are excluded.
   - Perimeter access throat (`is_perimeter_access == true` on an arterial boundary of a `HighArmedRisk` or `RestrictedRoad` polygon/sector, with `car_passable == true`): `{StandardPatrol, MotoPatrol, TacticalUnit}` with `min_paired_units = 1`, keeping perimeter containment eligible without authorizing interior entry.

2. **Minimum Tactical Pairing (`min_paired_units >= 2`)**:
   Let $z_{j, \text{Tactical}}(x) = \sum_{u : \text{type}(u)=\text{TacticalUnit}} \mathbb{I}(x_u = j)$ be the count of tactical units stationed at Base Point $j$ (or within its designated mutual-support cluster $C_{\text{pair}}(j)$ of travel time $\le 1.5\text{ min}$). For every interior `HighArmedRisk` Base Point $j$:
   $$z_{j, \text{Tactical}}(x) > 0 \implies \sum_{j' \in C_{\text{pair}}(j)} z_{j', \text{Tactical}}(x) \ge \text{min\_paired\_units}[j] \quad (\ge 2)$$
   Single isolated tactical placements (`count == 1`) in `HighArmedRisk` are **strictly infeasible**—constructive heuristics insert paired tactical units atomically as a 2-unit move, and local-search swaps either move a paired partner along or relocate both units out together.

3. **Perimeter Attenuation & Routing Exclusion ($\gamma_{\text{perim}} \in [0, 1]$)**:
   Non-entering unit types stationed at a perimeter Base Point $j_{\text{perim}}$ (`StandardPatrol` or `MotoPatrol` outside `HighArmedRisk`; `StandardPatrol` outside `RestrictedRoad`) cover adjacent `RegularUrban` neighbors at full $p_{ij,t}$ and contribute attenuated containment coverage $\gamma_{\text{perim}} \cdot p_{ij,t}$ (e.g., $\gamma_{\text{perim}} = 0.35$) strictly to **border** microzones of the restricted polygon/sector—capturing escape-route interdiction while leaving deep interior microzones uncovered (`0`) unless serviced by eligible interior assets (`MotoPatrol` inside `RestrictedRoad` or paired `TacticalUnit` inside `HighArmedRisk`).

---

## 4. Physical Stacking Caps (`max_units`)

Even though $1 - \prod(1 - p_{ij,t})$ produces natural diminishing returns, physical curb space and tactical dispersion require hard upper bounds:

1. **Per-Base-Point Cap (`max_units_pb[j]`)**:
   $$\sum_{u \in U_{\text{deployed}}} \mathbb{I}(x_u = j) \le \text{max\_units\_pb}[j] \qquad \forall j \in J$$
   Default: `1` for narrow intersections, `2` for arterial plazas / tactical pairing points (`max_units_pb[j] >= min_paired_units[j]` enforced by schema validation).
2. **Per-Region Cap (`max_units_region[r]`, optional)**:
   $$\sum_{u \in U_{\text{deployed}}} \mathbb{I}(\text{region}(x_u) = r) \le \text{max\_units\_region}[r] \qquad \forall r \in R$$
   Prevents macro-sector over-saturation even under extreme weight settings.

---

## 5. Territorial Coverage Floors (Regional Equity)

Partition $I$ into administrative regions $r \in R$ (e.g., SSP-SP *Delegacia* districts or PMESP Battalion sectors). Define the demand-weighted coverage fraction of region $r$ as:

$$c_r(x) = \frac{\sum_{i \in r} D_i \cdot C_i(x)}{D_r}, \qquad D_r = \sum_{i \in r} D_i > 0$$

where regional attention weight $D_r$ aggregates historical crime severity alongside regional demographic and contextual exposure (`pop_density` / `pop_density_norm`, Censo 2022 youth/elderly age-risk profile `pop_age_index` / `pop_age_norm`, `circulation_poi_norm`, and `vulnerability_norm`; see [02-spatial-and-demand-model.md](02-spatial-and-demand-model.md) §3.3).

To prevent the optimizer from emptying quieter residential districts to chase marginal gains in dense downtown hotspots—while keeping small fleet sizes ($P = 1 \dots 10$) mathematically feasible during fleet-sizing sweeps—PatrolOpt enforces equity at two levels:

### 5.1 Search Objective Penalty (Soft Floor + Maximin)
During heuristic optimization for any fixed $P$, total cost minimizes uncovered risk plus regional inequity:

$$F_{\text{static}}(x) = \underbrace{\sum_{i \in I} D_i (1 - C_i(x))}_{\text{UncoveredRisk}(x)} - \underbrace{\lambda_1 \cdot D_{\text{total}} \cdot \min_{r \in R} c_r(x)}_{\text{lifts worst-off sector}} + \underbrace{\lambda_2 \sum_{r \in R} \max\!\left(0, f_r - c_r(x)\right) \cdot D_r}_{\text{penalizes floor violations}}$$

- $f_r \in [0, 1]$: Target minimum coverage floor for region $r$ (e.g., $f_r = 0.55$, $0.70 \times$ citywide target, or demographic/vulnerability-adjusted floors incorporating regional `pop_age_index` and `vulnerability_norm`).
- Scaling $\lambda_1$ by $D_{\text{total}} = \sum_{i \in I} D_i$ and $\lambda_2$ by $D_r$ makes both equity weights dimensionless and invariant to city size or number of H3 cells while prioritizing high-attention regions in deficit recovery.

### 5.2 Hard SLA & Floor Compliance Check (for $P^*$ Selection)
For each fleet size $P$ on the sizing curve, `solver-core` evaluates hard territorial compliance:

$$\text{EquityCompliant}(x) \iff \forall r \in R: \; c_r(x) \ge f_r \quad \land \quad \overline{T}_{\text{resp}, r}(x) \le T_r^{\max}$$

Recommended fleet size $P^*$ in SLA mode requires `EquityCompliant(x) == true` (unless $P_{\max}$ itself is insufficient, in which case the API returns `sla_met: false` alongside the closest feasible allocation at $P_{\max}$ and lists the deficit regions).

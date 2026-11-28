# 02 — Spatial Discretization, Travel Time & Composite Demand Model

## 1. Decoupled Spatial Representation ($I$ vs. $J$)

A classic flaw in grid-based location models is forcing patrol units to stand at grid-cell centroids. In São Paulo, an H3 hexagon centroid frequently lands inside the Pinheiros River, on an impassable hillside roof cluster, inside a closed park, or mid-span on a limited-access expressway (*Marginal*).

Yama strictly separates **where demand is measured ($I$)** from **where units may stand ($J$)**:

### 1.1 Demand Microzones ($I$)
- **Geometry**: Uber **H3 hexagonal grid at resolution 9** (~174 m average edge length, ~0.105 km² cell area).
- **Role**: Captures fine-grained street-level variation in crime incidence, demographic exposure (density and age-risk), foot traffic, and social vulnerability without blurring block-scale hotspots across entire districts.
- **Attributes per microzone $i \in I$**:
  - `h3_index`: Canonical 64-bit H3 index string (e.g., `"89a8100c2abffff"`).
  - `region_id` ($r \in R$): Administrative macro-region ID (SSP-SP *Delegacia* district or PMESP Battalion sector).
  - `zone_tier`: `ZoneTier` (`RegularUrban`, `RestrictedRoad`, or `HighArmedRisk`), resolved as `max(macro_polygon_or_sector_tier, local_microzone_tier)` under severity order `RegularUrban < RestrictedRoad < HighArmedRisk` (optionally evaluated for the active `TimeWindow` $w$; see [03-operational-doctrine.md](03-operational-doctrine.md) §1.2).
  - Demand sub-components (`weighted_crimes`, `pop_density_norm`, `pop_age_norm`, `circulation_poi_norm`, `vulnerability_norm`) materialized for the active `TimeWindow` $w$, and resulting time-aware composite demand $D_{i,w} \ge 0$.

### 1.2 Candidate Base Points ($J$ — *Pontos-Base / PBs*)
- **Geometry**: Discrete point locations $(\text{lat}_j, \text{lon}_j)$ snapped directly to eligible nodes/edges of the **OpenStreetMap (OSM)** navigable street network.
- **Extraction Sources in ETL (`etl/sources/osm.py`)**:
  1. Primary and secondary road intersections (`highway IN ('primary', 'secondary', 'tertiary')`).
  2. High-visibility arterial pull-offs, public squares (*praças*), and transit terminal forecourts.
  3. **Perimeter Access Nodes**: Road entry/exit throats bordering `RestrictedRoad` or `HighArmedRisk` macro-polygons/sectors (enabling perimeter containment and escape-route coverage without interior entry).
  4. **Structural Chokepoints**: Bridge heads (*pontes sobre Tietê/Pinheiros*), viaduct ramps, and tunnel portals.
- **Pruning**: Locations inside hard physical exclusions (airports, military compounds, gated private industrial yards, expressway lanes without shoulders) are excluded during ETL construction.
- **Attributes per Base Point $j \in J$**:
  - `pb_id`: Dense integer index $0 \dots |J|-1$ in `solver-core` plus stable external string ID.
  - `lat`, `lon`, `region_id`, `zone_tier`, `is_perimeter_access: bool`. For interior PBs (`is_perimeter_access == false`), `zone_tier` inherits the enclosing macro-polygon/sector floor (`max(macro_tier, local_pb_tier)`); exterior boundary PBs (`is_perimeter_access == true`) on navigable arterials remain perimeter-eligible.
  - `allowed_unit_types`: Bitmask/list of `UnitType` classes doctrinally permitted at $j$ (derived from resolved `ZoneTier`, `is_perimeter_access`, and local road width/`car_passable` rules).
  - `max_units`: Hard physical stacking capacity at $j$ (typically `1` or `2` for standard intersections; `2`–`4` for large staging plazas or tactical perimeter bases).

### 1.3 Administrative Regions ($R$) & Regional Context
Microzones $I$ partition into macro-regions $r \in R$ (SSP-SP *Delegacia* districts or PMESP Battalion sectors). Each region $r \in R$ tracks:
- **Regional attention metrics**: Population density (`pop_density`), Censo 2022 youth/elderly age-risk index (`pop_age_index`), aggregated window-sliced microzone crime and contextual exposure (`weighted_crimes`, `pop_density_norm`, `pop_age_norm`, `circulation_poi_norm`, `vulnerability_norm`), and time-aware composite attention weight $D_{r,w} = \sum_{i \in r} D_{i,w}$.
- **Sector doctrine & equity parameters**: Macro-polygon/sector restriction overlays resolved onto interior microzones and Base Points during ETL (`zone_tier`), plus `coverage_floor` ($f_r$ / $f_{r,w}$), `max_response_min` ($T_r^{\max}$ / $T_{r,w}^{\max}$), and `max_units`.

### 1.4 Operational Time Windows (`TimeWindow` $w$)
Urban crime patterns, pedestrian/commercial circulation, and road congestion shift sharply across the 24-hour cycle and between weekdays and weekends. Yama parameterizes both demand and network travel times by an operational **time window** $w = (\text{id}, \text{start\_hour}, \text{end\_hour}, \text{day\_type}) \in \mathcal{W}$ evaluated in local São Paulo time (`America/Sao_Paulo`):

- **Shift / Time-of-Day Slices (`start_hour`–`end_hour`)**: Configurable local-time intervals (supporting midnight wrap-around when `end_hour <= start_hour`, e.g., `22:00–06:00`). Canonical 6-hour operational slices are:
  - `morning_06_12` (`06:00–12:00`): Morning commuter surge, school arrivals, daytime business opening.
  - `afternoon_12_18` (`12:00–18:00`): Commercial/retail peak, school dismissal, afternoon transit flow.
  - `evening_18_00` (`18:00–24:00`): Evening transit rush (`18:00–21:00`), commercial closing, and peak nightlife/street-robbery activity.
  - `late_night_00_06` (`00:00–06:00`): Free-flow road network, late nightlife/corridor dispersal, and residential overnight exposure.
  - *(Alternative operational shifts—such as an explicit `evening_peak` `18:00–22:00` + `late_night` `22:00–06:00` split, 12-hour `daytime` / `night` rosters, or `all_day` `00:00–24:00`—use the exact same parameterization.)*
- **Weekday / Weekend Filter (`day_type`, optional)**: `all` (default, 7-day average), `weekday` (Monday–Friday), or `weekend` (Saturday–Sunday and statutory holidays), separating commuter/school activity from weekend leisure, nightlife, and commercial surges.
- **Pre-Search Window Resolution (`TimeWindow` $\to$ `ResolvedProblem`)**: Consistent with Guardrail 2 and the $O(|\mathcal{N}(j)|)$ scalar evaluator in [01-architecture-and-scope.md](01-architecture-and-scope.md) §2.1, Yama does **not** solve across a multi-scenario `(K, |I|)` matrix inside the search loop. An `instance.json` (`"schema": 1`) artefact may either carry flat single-window values or bundle pre-sliced `time_windows` (plus `metadata.default_time_window`, per-microzone `by_time_window[w]` overrides, and per-edge `congestion_by_window[w]` factors). Prior to search, `solver-core` resolves the single requested `time_window` (or `hour_of_day` mapped to its enclosing window, defaulting to `metadata.default_time_window`) into a flat, immutable `ResolvedProblem`, keeping `/plan` and `/rebalance` strictly scalar and sub-millisecond per move.

---

## 2. Time-Aware Road-Network Travel Time ($t_{ij,t}(w)$ and $t_{jj',t}(w)$)

Euclidean distance is rejected for coverage modeling because rivers, rail corridors, hills, one-way arterial pairs, and viaducts distort straight-line proximity by up to $5\times$.

### 2.1 Precomputed Sparse Baseline Routing Matrices
Python ETL first precomputes nominal baseline directional travel times (in **minutes**, representing uncrowded off-peak / nominal network flow) using **OSRM** (`table` API) or **OSMnx / igraph** shortest-path routing with class-specific road speeds:

1. **Baseline Patrol-to-Demand Matrix ($t_{ij, \text{mode}}^{\text{base}}$)**:
   - Travel time in minutes from Base Point $j \in J$ to the nearest road-accessible snap point of microzone $i \in I$ for $\text{mode} \in \{\text{car}, \text{moto}\}$.
   - `MotoPatrol` uses a dedicated two-wheeler baseline speed profile (or nominal lane-filtering factor $\alpha_{\text{moto}}^{\text{base}} \in [0.75, 0.90]$ on shared carriageways) and can traverse `RestrictedRoad` segments where four-wheeled vehicles cannot enter ($t_{ij,\text{car}}^{\text{base}} = \infty$, omitted from four-wheeled interior edges).
   - For `HighArmedRisk` and non-`car_passable` `RestrictedRoad` macro-polygons/microzones, ineligible unit types cannot stage inside (`allowed_unit_types`), while eligible perimeter PBs (`is_perimeter_access == true`) retain `perimeter_factor` ($\gamma_{\text{perim}} \in (0, 1)$) strictly to adjacent border microzones and omit deep interior coverage edges (`0`).
2. **Baseline Base-to-Base Reposition Matrix ($t_{jj', \text{mode}}^{\text{base}}$)**:
   - Road travel time in minutes from current Base Point $j \in J$ to target Base Point $j' \in J$ for evaluating dynamic `/rebalance` movement costs and `max_reposition_minutes` reachability.

### 2.2 Window Congestion Multipliers & Per-Edge Overrides
To capture diurnal traffic asymmetry—particularly how São Paulo arterial congestion degrades four-wheeled patrol response far more severely than lane-filtering motorcycles—travel times for `TimeWindow` $w$ are parameterized by mode-specific **window congestion multipliers** (`car_travel_multiplier` $\mu_{\text{car}}(w) > 0$ and `moto_travel_multiplier` $\mu_{\text{moto}}(w) > 0$) plus **optional per-edge congestion overrides** (`congestion_by_window[w]` $\gamma^{\text{edge}}_{e}(w) > 0$):

$$t_{ij,t}(w) = \begin{cases} \infty & \text{if edge } (i, j) \text{ is physically impassable for } \text{mode}(t), \\[4pt] \gamma^{\text{edge}}_{ij, \text{mode}(t)}(w) \cdot t_{ij, \text{mode}(t)}^{\text{base}} & \text{if an explicit per-edge override exists for } (i, j, w), \\[4pt] \mu_{\text{mode}(t)}(w) \cdot t_{ij, \text{mode}(t)}^{\text{base}} & \text{otherwise,} \end{cases}$$

and identically for Base-to-Base reposition times $t_{jj', t}(w)$:

$$t_{jj',t}(w) = \begin{cases} \gamma^{\text{edge}}_{jj', \text{mode}(t)}(w) \cdot t_{jj', \text{mode}(t)}^{\text{base}} & \text{if an explicit per-edge override exists for } (j, j', w), \\[4pt] \mu_{\text{mode}(t)}(w) \cdot t_{jj', \text{mode}(t)}^{\text{base}} & \text{otherwise,} \end{cases}$$

where $\text{mode}(t) = \text{car}$ for `StandardPatrol` and `TacticalUnit` (four-wheeled vehicles), and $\text{mode}(t) = \text{moto}$ for `MotoPatrol`. When an edge provides `congestion_by_window[w]`, it acts as an explicit edge-level congestion multiplier override replacing (or, for `MotoPatrol`, scaling proportionally with $\mu_{\text{moto}}(w) / \mu_{\text{car}}(w)$ unless a mode-specific time override is pre-baked by ETL) the citywide window multiplier $\mu_{\text{mode}(t)}(w)$.

- **Representative São Paulo Window Multipliers**:

  | `TimeWindow` $w$ | `car_travel_multiplier` ($\mu_{\text{car}}(w)$) | `moto_travel_multiplier` ($\mu_{\text{moto}}(w)$) | Operational Dynamics |
  |---|---|---|---|
  | `morning_06_12` / `evening_18_00` *(peak rush)* | `1.35` | `1.08` | Heavy arterial gridlock slows `StandardPatrol`/`TacticalUnit` by `+35%`, while `MotoPatrol` lane-filtering (*corredor*) holds slowdown to `+8%`. |
  | `afternoon_12_18` *(weekday daytime)* | `1.15` | `1.02` | Moderate commercial/delivery congestion across expanded center corridors. |
  | `weekend` *(daytime)* | `0.95` | `0.92` | Lighter commuter traffic outside localized shopping/park corridors. |
  | `late_night_00_06` *(free-flow)* | `0.75` | `0.78` | Free-flow arterials accelerate four-wheeled patrol response by `25%` and narrow the relative speed gap with motorcycles. |

- **Per-Edge Congestion Overrides (`congestion_by_window`)**: Optional edge-level overrides ($\gamma^{\text{edge}}_{e}(w) \ne \mu_{\text{car}}(w)$) allow ETL or traffic feeds to encode localized corridor bottlenecks (e.g., Marginal Tietê/Pinheiros, Radial Leste, Av. 23 de Maio during peak rush), reversible rush-hour lanes (*faixas reversíveis*), or event/flooding slowdowns on specific `(pb_id, cell_id)` or `(from_pb_id, to_pb_id)` pairs without altering citywide multipliers.
- **Sparse Serialization & Cutoff Rule**: `ResolvedProblem` retains edges with $t_{ij,t}(w) \le T_{\text{cutoff}}(t)$ (e.g., `12–14 min`) and $t_{jj',t}(w) \le \text{max\_reposition\_minutes\_cap}$ (e.g., `15 min`). When ETL serializes baseline `car_minutes` / `moto_minutes` alongside `time_windows` in `instance.json`, it must retain baseline edges up to $T_{\text{cutoff}} / \min_{w} \mu_{\text{mode}}(w)$ (e.g., $12.0 / 0.75 = 16.0\text{ min}$) before applying window multipliers and per-edge overrides inside `solver-core`, ensuring free-flow windows (`0.75x`) never lose valid reachable cells.
- **Impact on `/rebalance`**: Because `POST /rebalance` resolves $t_{jj',t}(w)$ for the requested `time_window` / `hour_of_day` before evaluating `max_reposition_minutes` feasibility and the $\lambda_{\text{dist}} \cdot t_{\text{pb}}(x_u^{\text{curr}}, x_u)$ transit penalty, four-wheeled units naturally pull back to tighter backfill radii during `1.35x` rush hours while `MotoPatrol` retains wider cross-sector mobility.

> [!NOTE]
> **Offline Fallback Routing**: When neither an OSRM server nor cached OSM graph artefacts are present locally, `etl/sources/synthetic.py` builds a planar street-grid + barrier graph (simulating river bridges and steep *viela* edges), computes exact baseline Dijkstra road times over that synthetic graph, and applies the active `TimeWindow` multipliers and any synthetic corridor congestion overrides—preserving realistic non-Euclidean barrier and time-of-day behavior in offline tests.

---

## 3. Time-Aware Composite Demand Index ($D_{i,w}$)

To prevent a single hyper-violent outlier microzone from starving the rest of the city while accounting for time-of-day crime dynamics, human exposure, demographic age-risk, and social vulnerability, composite demand $D_{i,w}$ for each microzone $i \in I$ in `TimeWindow` $w$ is defined as:

$$D_{i,w} = \underbrace{\ln\!\left(1 + \text{WeightedCrimes}_{i,w}\right)}_{\text{outlier dampening}} \times \left( w_1 \cdot \widehat{\text{Demog}}_i + w_2 \cdot \widehat{\text{CirculationPOI}}_{i,w} + w_3 \cdot \widehat{\text{Vulnerability}}_i + \varepsilon_{\text{base}} \right)$$

where the structural demographic exposure sub-factor $\widehat{\text{Demog}}_i \in [0, 1]$ explicitly blends **population density** and **population age**:

$$\widehat{\text{Demog}}_i = \alpha_{\text{dens}} \cdot \widehat{\text{PopDensity}}_i + \alpha_{\text{age}} \cdot \widehat{\text{PopAge}}_i, \qquad \alpha_{\text{dens}}, \alpha_{\text{age}} \ge 0, \quad \alpha_{\text{dens}} + \alpha_{\text{age}} = 1$$

*(Equivalently, $w_1 \cdot \widehat{\text{Demog}}_i = w_{\text{dens}} \widehat{\text{PopDensity}}_i + w_{\text{age}} \widehat{\text{PopAge}}_i$ with $w_{\text{dens}} = w_1 \alpha_{\text{dens}}$ and $w_{\text{age}} = w_1 \alpha_{\text{age}}$.)*

### 3.1 Input Components & Time-Window Normalization
All contextual factors are normalized independently across $i \in I$ onto **$[0, 1]$** (using 99th-percentile Winsorized min-max scaling $\hat{z}_i = \min\!\left(1, \frac{z_i - z_{\min}}{P_{99}(z) - z_{\min}}\right)$ within active window $w$—or against a global cross-window $P_{99}$ reference when comparing absolute demand totals across shifts—to prevent single data spikes from crushing variance):

1. **`WeightedCrimes_{i,w}` ($\ge 0$, unnormalized before $\ln$)**:
   $$\text{WeightedCrimes}_{i,w} = \sum_{k \in \mathcal{K}} \theta_k \cdot N_{i,k,w}$$
   where $N_{i,k,w}$ is the deduplicated count of SSP-SP *Boletins de Ocorrência* of offense nature $k$ inside H3 cell $i$ whose occurrence timestamp (`DATA_OCORRENCIA_BO` / `HORA_OCORRENCIA_BO`, falling back to registration time only if flagged and logged) falls inside `TimeWindow` $w$ (both the hour-of-day interval—handling overnight wrap-around such as `22:00–06:00`—and optional `weekday` vs. `weekend` day-type filter), and $\theta_k > 0$ is the severity weight (e.g., violent street robbery weighted higher than unattended property theft). Records with missing/unparseable timestamps when time slicing is active are excluded and their drop rate is logged explicitly. *(When comparing shifts of unequal length, such as a 4-hour `evening_peak` vs. an 8-hour `late_night`, ETL may optionally normalize $N_{i,k,w}$ by window hours or day count into an hourly/per-shift rate prior to $\ln(1 + \cdot)$.)*
2. **`PopDensity_i` $\to \widehat{\text{PopDensity}}_i = \text{pop\_density\_norm}_i \in [0, 1]$**:
   Resident population per km² disaggregated from **IBGE Censo 2022** census tracts (*setores censitários*) onto H3 res-9 cells via areal interpolation (static across windows; anchors residential overnight exposure when non-residential daytime POIs go dormant).
3. **`PopAge_i` $\to \widehat{\text{PopAge}}_i = \text{pop\_age\_norm}_i \in [0, 1]$**:
   Demographic age-risk exposure profile disaggregated from **IBGE Censo 2022** census-tract age brackets onto H3 res-9 cells via population-weighted areal interpolation (falling back to the parent region's `pop_age_index` when tract-level age detail is omitted, or reverting $\widehat{\text{Demog}}_i$ cleanly to $\widehat{\text{PopDensity}}_i$ when age strata are absent). Captures the weighted share of high-exposure youth (ages 15–29, elevated street-robbery and night-circulation exposure) and vulnerable elderly residents (ages 60+, heightened physical/robbery vulnerability):
   $$\text{PopAge}_i = \eta_{\text{youth}} \cdot \text{Share}_{15\text{–}29, i} + \eta_{\text{elderly}} \cdot \text{Share}_{60+, i}, \qquad \eta_{\text{youth}} + \eta_{\text{elderly}} = 1 \quad (\text{default } 0.60,\; 0.40)$$
   before Winsorized min-max normalization onto $[0, 1]$.
4. **`CirculationPOI_{i,w}` $\to \widehat{\text{CirculationPOI}}_{i,w} = \text{circulation\_poi\_norm}_{i,w} \in [0, 1]$**:
   Time-active ambient pedestrian/vehicular activity proxy built from **OpenStreetMap / GeoSampa POIs**:
   $$\text{CirculationPOI}_{i,w} = \sum_{c \in \mathcal{C}_{\text{POI}}} \omega_c(w) \cdot M_{i,c}$$
   where $M_{i,c}$ is the count/intensity of POI class $c$ in (or kernel-smoothed onto) cell $i$, and $\omega_c(w) \ge 0$ is the time-active weight for `TimeWindow` $w$:
   - **`morning_06_12` / `afternoon_12_18` (`weekday`)**: High $\omega_c(w)$ on metro/CPTM/bus terminals, office/financial districts (Paulista, Faria Lima, Berrini, Centro), banks, retail streets (e.g., 25 de Março, Brás), hospitals, and schools/universities (arrival/dismissal peaks); `0` on closed nightlife venues.
   - **`evening_18_00`**: Peak $\omega_c(w)$ on commuter transit interchanges (Sé, Luz, Barra Funda, Pinheiros, Terminal Santo Amaro), evening retail, and restaurant/bar strips.
   - **`late_night_00_06` / `weekend` nights**: High $\omega_c(w)$ on nightlife, bars, clubs, 24h services, and **night-active transit exits / overnight bus corridors** (*corujão* stops and last-train station exits where late pedestrians are exposed), while closed schools, banks, and daytime offices drop to `0`.
   This ensures commercial hubs receive realistic exposure during business hours without misallocating midnight patrols toward shuttered office towers or schools.
5. **`Vulnerability_i` $\to \widehat{\text{Vulnerability}}_i \in [0, 1]$**:
   Socio-territorial vulnerability index derived from **GeoSampa / IPVS (Índice Paulista de Vulnerabilidade Social)** and urban infrastructure deficits (static across windows), countering historical under-reporting bias in underserved peripheries.
6. **Weights $(w_1, w_2, w_3)$, Demographic Blend $(\alpha_{\text{dens}}, \alpha_{\text{age}})$, and Baseline Floor $\varepsilon_{\text{base}}$**:
   - Top-level weights satisfy $w_1, w_2, w_3 \ge 0$ and $w_1 + w_2 + w_3 = 1$, and demographic weights default to $\alpha_{\text{dens}} = 0.65$, $\alpha_{\text{age}} = 0.35$ (falling back to $(1.0, 0.0)$ when neither `pop_age_norm` nor `pop_age_index` is supplied), making every factor's relative contribution transparent and auditable.
   - $\varepsilon_{\text{base}}$ (default `0.05`) ensures that if an industrial/highway corridor records real violent crimes ($\text{WeightedCrimes}_{i,w} > 0$) during window $w$ despite near-zero resident population and active POIs, $D_{i,w}$ retains a small non-zero floor rather than collapsing strictly to zero.

### 3.2 Preset Re-Weighting & Window Resolution Without Re-Running ETL
Each microzone in `instance.json` carries flat default scalars `(weighted_crimes, pop_density_norm, pop_age_norm, circulation_poi_norm, vulnerability_norm)` (with `pop_age_norm` optional) and optional `by_time_window[w]` slices (`weighted_crimes`, `circulation_poi_norm`, optional `zone_tier`) alongside regional `pop_density` and `pop_age_index`. When `/plan` or `/rebalance` is invoked with a `time_window` (or `hour_of_day`) and named preset carrying `(w_1, w_2, w_3)` (and optional demographic blend `(\alpha_{\text{dens}}, \alpha_{\text{age}})`), `solver-core` resolves `TimeWindow` $w \to$ `ResolvedProblem` and materializes $D_{i,w}$ and regional $D_{r,w}$ across 10,000 cells in $< 0.2\text{ ms}$ without re-running ETL.

### 3.3 Region Attention Weighting & Regional Metrics ($D_{r,w}$)
At the administrative region level $r \in R$ within active `TimeWindow` $w$:
- **Total Regional Attention Weight**: $D_{r,w} = \sum_{i \in r} D_{i,w}$ combines all microzone window crime severity, population density (`pop_density` / `pop_density_norm`), age-risk exposure (`pop_age_index` / `pop_age_norm`), time-active POI circulation (`circulation_poi_norm`), and socio-territorial vulnerability within $r$, weighting both regional equity deficit penalties $\lambda_2 \max(0, f_{r,w} - c_{r,w}(x)) \cdot D_{r,w}$ and demand-weighted regional KPIs ($c_{r,w}(x)$, $\overline{T}_{\text{resp}, r, w}(x)$).
- **Region Demographic & Risk Metrics**: ETL records region-level `pop_density` and population-weighted `pop_age_index` alongside aggregated `weighted_crimes_{r,w} = \sum_{i \in r} \text{WeightedCrimes}_{i,w}` and exposure-weighted `circulation_poi_norm` / `vulnerability_norm` summaries. These regional indicators surface in district equity diagnostics and optionally inform risk-adjusted regional floors $f_{r,w}$ (e.g., lifting $f_{r,w}$ when a region exhibits elevated `pop_age_index` and `vulnerability_norm`).

---

## 4. Probabilistic Coverage & Diminishing Returns

### 4.1 Pairwise Coverage Kernel $p_{ij,t}(w)$
A unit of type $t \in \text{UnitType}$ stationed at Base Point $j \in J$ provides preventive deterrence and rapid-response coverage $p_{ij,t}(w) \in [0, 1]$ to microzone $i \in I$ during `TimeWindow` $w$ as a smooth decreasing function of window-adjusted road travel time $t_{ij,t}(w)$:

$$p_{ij,t}(w) = \begin{cases} 0 & \text{if } t_{ij,t}(w) > T_{\max}(t) \text{ or doctrine (in window } w\text{) forbids } t \text{ covering } i \text{ from } j, \\[6pt] p_{\max}(t) \cdot \dfrac{1}{1 + \exp\!\left(\kappa \cdot (t_{ij,t}(w) - \tau_{\text{sla}}(t))\right)} & \text{otherwise.} \end{cases}$$

- $\tau_{\text{sla}}(t)$: Inflection response time (e.g., `5.0 min` for `StandardPatrol`, `4.0 min` for `MotoPatrol`), where coverage effectiveness is $0.5 \cdot p_{\max}(t)$.
- $p_{\max}(t) \in (0, 1)$ (default `0.85`–`0.92`): Reflects that even a co-located unit has non-zero ambient busy/visibility imperfection, keeping $1 - p_{ij,t}(w) > 0$ cleanly bounded away from zero.
- $\kappa > 0$ (default `1.0 min⁻¹`): Controls steepness around the SLA target.
- Because $t_{ij,\text{car}}(w)$ scales by `car_travel_multiplier(w)` (e.g., `1.35x` at peak rush vs. `0.75x` late night) while $t_{ij,\text{moto}}(w)$ scales by `moto_travel_multiplier(w)` (`1.08x` vs. `0.78x`), $p_{ij,t}(w)$ naturally shrinks four-wheeled reach during rush hour while preserving `MotoPatrol` coverage radius.

### 4.2 Multi-Unit Cumulative Saturation
Assuming independent coverage availability across $U_{\text{avail}}$ active patrol units positioned at $x = (x_u)_{u \in U_{\text{avail}}}$ during window $w$, the cumulative coverage of microzone $i$ is:

$$C_{i,w}(x) = 1 - \prod_{u \in U_{\text{avail}}} \left(1 - p_{i, x_u, \text{type}(u)}(w)\right)$$

**Why this eliminates naive unit stacking automatically**:
Suppose a single unit at $t_{ij}(w) = 1\text{ min}$ yields $p = 0.80$:
- **1st unit**: $C_i = 0.800$ (**$+80.0\%$** risk reduction)
- **2nd unit**: $C_i = 1 - 0.20^2 = 0.960$ (**$+16.0\%$** marginal gain — valuable backup redundancy in major hotspots)
- **3rd unit**: $C_i = 1 - 0.20^3 = 0.992$ (**$+3.2\%$** marginal gain)
- **5th unit**: $C_i = 1 - 0.20^5 = 0.99968$ (**$+0.03\%$** marginal gain — solver naturally prefers deploying the 5th unit elsewhere)

### 4.2.1 Demand-Driven Workload (hot areas need more than one vehicle)
A single vehicle cannot serve a dense, high-crime microzone as fully as a quiet one. The kernel is therefore multiplied by a per-cell availability factor

$$a_i = \min\left(1, \frac{1 + \beta}{1 + \beta \cdot D_i / \bar{D}}\right), \qquad p'_{ij,t} = a_i \cdot p_{ij,t}$$

with $\bar{D}$ the mean composite demand over cells with $D_i > 0$ and $\beta$ = `workload_beta` (default `0.5`; `0` disables the factor). An average cell is unaffected ($a_i = 1$); a cell with $3\times$ the mean demand gets $a_i = 0.6$, so a second and third vehicle there add far more than they would elsewhere. Base points near such demand carry a higher `max_units` (ETL: `2`–`4` by local demand quantile), so the solver can stack vehicles where it pays.

### 4.2.2 Fleet-Dependent Reach
The catalog's $\tau_{\text{sla}}(t)$ and $T_{\max}(t)$ describe a vehicle's reach at a reference fleet size `metadata.reference_fleet_size` ($N_{\text{ref}}$). With fewer vehicles each one must patrol a wider area, at the cost of longer travel times; with more, each concentrates on a smaller one:

$$s = \text{clamp}\left(\sqrt{N_{\text{ref}} / N},\; s_{\min},\; s_{\max}\right), \qquad \tau' = s\,\tau,\quad T'_{\max} = s\,T_{\max},\quad \kappa' = \kappa / s$$

where $N$ is the total fleet of the request (deployable + busy units for `/plan`, units in the fleet state for `/rebalance`) and $(s_{\min}, s_{\max})$ = (`reach_scale_min`, `reach_scale_max`) default `(0.5, 2.0)`. The curve keeps its shape; $p_{\max}$ is unchanged, and the price of the wider reach appears in the response-time metrics. One scale is used for the whole request, including its sizing curve. Without `reference_fleet_size`, $s = 1$. Instance travel pairs must extend to $s_{\max} \cdot T_{\max}$.

### 4.3 Expected Uncovered Risk & Effective Response Time
For active `TimeWindow` $w$, citywide expected uncovered risk is the scalar sum:

$$\text{UncoveredRisk}_w(x) = \sum_{i \in I} D_{i,w} \cdot (1 - C_{i,w}(x)) = \sum_{i \in I} D_{i,w} \prod_{u \in U_{\text{avail}}} \left(1 - p_{i, x_u, \text{type}(u)}(w)\right)$$

Total covered risk fraction is:

$$\text{PctRiskCovered}_w(x) = 100 \times \left(1 - \frac{\text{UncoveredRisk}_w(x)}{\sum_{i \in I} D_{i,w}}\right)$$

And demand-weighted **Mean First-Arrival Response Time** across covered/reachable microzones in window $w$ is reported as:

$$\overline{T}_{\text{resp}, w}(x) = \frac{\sum_{i \in I} D_{i,w} \cdot \min\!\left(T_{\text{pen}}, \; \min_{u \in U_{\text{avail}}} t_{i, x_u, \text{type}(u)}(w)\right)}{\sum_{i \in I} D_{i,w}}$$

where $T_{\text{pen}}$ (e.g., `15.0 min`) caps unreached cells so mean response time remains well-defined even at $P = 1$.

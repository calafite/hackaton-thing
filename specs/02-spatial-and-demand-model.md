# 02 — Spatial Discretization, Travel Time & Composite Demand Model

## 1. Decoupled Spatial Representation ($I$ vs. $J$)

A classic flaw in grid-based location models is forcing patrol units to stand at grid-cell centroids. In São Paulo, an H3 hexagon centroid frequently lands inside the Pinheiros River, on an impassable hillside roof cluster, inside a closed park, or mid-span on a limited-access expressway (*Marginal*).

PatrolOpt strictly separates **where demand is measured ($I$)** from **where units may stand ($J$)**:

### 1.1 Demand Microzones ($I$)
- **Geometry**: Uber **H3 hexagonal grid at resolution 9** (~174 m average edge length, ~0.105 km² cell area).
- **Role**: Captures fine-grained street-level variation in crime incidence, demographic exposure (density and age-risk), foot traffic, and social vulnerability without blurring block-scale hotspots across entire districts.
- **Attributes per microzone $i \in I$**:
  - `h3_index`: Canonical 64-bit H3 index string (e.g., `"89a8100c2abffff"`).
  - `region_id` ($r \in R$): Administrative macro-region ID (SSP-SP *Delegacia* district or PMESP Battalion sector).
  - `zone_tier`: `ZoneTier` (`RegularUrban`, `RestrictedRoad`, or `HighArmedRisk`), resolved as `max(macro_polygon_or_sector_tier, local_microzone_tier)` under severity order `RegularUrban < RestrictedRoad < HighArmedRisk`.
  - Demand sub-components (`weighted_crimes`, `pop_density_norm`, `pop_age_norm`, `circulation_poi_norm`, `vulnerability_norm`) and resulting composite demand $D_i \ge 0$.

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
- **Regional attention metrics**: Population density (`pop_density`), Censo 2022 youth/elderly age-risk index (`pop_age_index`), aggregated microzone crime and contextual exposure (`weighted_crimes`, `pop_density_norm`, `pop_age_norm`, `circulation_poi_norm`, `vulnerability_norm`), and composite attention weight $D_r = \sum_{i \in r} D_i$.
- **Sector doctrine & equity parameters**: Macro-polygon/sector restriction overlays resolved onto interior microzones and Base Points during ETL (`zone_tier`), plus `coverage_floor` ($f_r$), `max_response_min` ($T_r^{\max}$), and `max_units`.

---

## 2. Road-Network Travel Time ($t_{ij}$ and $t_{jj'}$)

Euclidean distance is rejected for coverage modeling because rivers, rail corridors, hills, one-way arterial pairs, and viaducts distort straight-line proximity by up to $5\times$.

### 2.1 Precomputed Sparse Routing Matrices
Python ETL precomputes directional travel times (in **minutes**) using **OSRM** (`table` API) or **OSMnx / igraph** shortest-path routing with class-specific road speeds:

1. **Patrol-to-Demand Matrix ($t_{ij, \text{mode}}$)**:
   - Travel time in minutes from Base Point $j \in J$ to the nearest road-accessible snap point of microzone $i \in I$.
   - Stored **sparsely**: only pairs with $t_{ij} \le T_{\text{cutoff}}$ (e.g., $12\text{ min}$) are serialized into `instance.json`.
   - `MotoPatrol` optionally applies a congestion/lane-filtering speed multiplier $\alpha_{\text{moto}} \in [0.70, 0.85]$ on `t_ij` (or uses a dedicated two-wheeler speed profile) and can traverse `RestrictedRoad` segments where four-wheeled vehicles cannot enter ($t_{ij,\text{car}} = \infty$, omitted from four-wheeled interior edges).
   - For `HighArmedRisk` and non-`car_passable` `RestrictedRoad` macro-polygons/microzones, ineligible unit types cannot stage inside (`allowed_unit_types`), while eligible perimeter PBs (`is_perimeter_access == true`) retain `perimeter_factor` ($\gamma_{\text{perim}} \in (0, 1)$) strictly to adjacent border microzones and omit deep interior coverage edges (`0`).
2. **Base-to-Base Reposition Matrix ($t_{jj'}$)**:
   - Road travel time in minutes from current Base Point $j \in J$ to target Base Point $j' \in J$, stored sparsely for pairs within `max_reposition_minutes_cap` (e.g., $\le 15\text{ min}$) to evaluate dynamic `/rebalance` movement costs.

> [!NOTE]
> **Offline Fallback Routing**: When neither an OSRM server nor cached OSM graph artefacts are present locally, `etl/sources/synthetic.py` builds a planar street-grid + barrier graph (simulating river bridges and steep *viela* edges) and computes exact Dijkstra road times over that synthetic graph, preserving realistic non-Euclidean barrier behavior in offline tests.

---

## 3. Composite Demand Index ($D_i$)

To prevent a single hyper-violent outlier microzone from starving the rest of the city while accounting for human exposure, demographic age-risk, and social vulnerability, demand $D_i$ for each microzone $i \in I$ is defined as:

$$D_i = \underbrace{\ln\!\left(1 + \text{WeightedCrimes}_i\right)}_{\text{outlier dampening}} \times \left( w_1 \cdot \widehat{\text{Demog}}_i + w_2 \cdot \widehat{\text{CirculationPOI}}_i + w_3 \cdot \widehat{\text{Vulnerability}}_i + \varepsilon_{\text{base}} \right)$$

where the demographic exposure sub-factor $\widehat{\text{Demog}}_i \in [0, 1]$ explicitly blends **population density** and **population age**:

$$\widehat{\text{Demog}}_i = \alpha_{\text{dens}} \cdot \widehat{\text{PopDensity}}_i + \alpha_{\text{age}} \cdot \widehat{\text{PopAge}}_i, \qquad \alpha_{\text{dens}}, \alpha_{\text{age}} \ge 0, \quad \alpha_{\text{dens}} + \alpha_{\text{age}} = 1$$

*(Equivalently, $w_1 \cdot \widehat{\text{Demog}}_i = w_{\text{dens}} \widehat{\text{PopDensity}}_i + w_{\text{age}} \widehat{\text{PopAge}}_i$ with $w_{\text{dens}} = w_1 \alpha_{\text{dens}}$ and $w_{\text{age}} = w_1 \alpha_{\text{age}}$.)*

### 3.1 Input Components & Normalization
All contextual factors are normalized independently across $i \in I$ onto **$[0, 1]$** (using 99th-percentile Winsorized min-max scaling $\hat{z}_i = \min\!\left(1, \frac{z_i - z_{\min}}{P_{99}(z) - z_{\min}}\right)$ to prevent single data spikes from crushing variance):

1. **`WeightedCrimes_i` ($\ge 0$, unnormalized before $\ln$)**:
   $$\text{WeightedCrimes}_i = \sum_{k \in \mathcal{K}} \theta_k \cdot N_{i,k}$$
   where $N_{i,k}$ is the deduplicated count of SSP-SP *Boletins de Ocorrência* of offense nature $k$ inside H3 cell $i$ during the target shift window (e.g., night vs. daytime), and $\theta_k > 0$ is the severity weight (e.g., violent street robbery weighted higher than unattended property theft).
2. **`PopDensity_i` $\to \widehat{\text{PopDensity}}_i = \text{pop\_density\_norm}_i \in [0, 1]$**:
   Resident population per km² disaggregated from **IBGE Censo 2022** census tracts (*setores censitários*) onto H3 res-9 cells via areal interpolation.
3. **`PopAge_i` $\to \widehat{\text{PopAge}}_i = \text{pop\_age\_norm}_i \in [0, 1]$**:
   Demographic age-risk exposure profile disaggregated from **IBGE Censo 2022** census-tract age brackets onto H3 res-9 cells via population-weighted areal interpolation (falling back to the parent region's `pop_age_index` when tract-level age detail is omitted, or reverting $\widehat{\text{Demog}}_i$ cleanly to $\widehat{\text{PopDensity}}_i$ when age strata are absent). Captures the weighted share of high-exposure youth (ages 15–29, elevated street-robbery and night-circulation exposure) and vulnerable elderly residents (ages 60+, heightened physical/robbery vulnerability):
   $$\text{PopAge}_i = \eta_{\text{youth}} \cdot \text{Share}_{15\text{–}29, i} + \eta_{\text{elderly}} \cdot \text{Share}_{60+, i}, \qquad \eta_{\text{youth}} + \eta_{\text{elderly}} = 1 \quad (\text{default } 0.60,\; 0.40)$$
   before Winsorized min-max normalization onto $[0, 1]$.
4. **`CirculationPOI_i` $\to \widehat{\text{CirculationPOI}}_i \in [0, 1]$**:
   Ambient pedestrian/vehicular activity proxy built from **OpenStreetMap / GeoSampa POIs**: metro/CPTM/bus terminals, schools, hospitals, retail corridors, banks, and night-economy venues. Ensures commercial centers with low resident population (e.g., Sé/República daytime) receive realistic exposure weight.
5. **`Vulnerability_i` $\to \widehat{\text{Vulnerability}}_i \in [0, 1]$**:
   Socio-territorial vulnerability index derived from **GeoSampa / IPVS (Índice Paulista de Vulnerabilidade Social)** and urban infrastructure deficits, countering historical under-reporting bias in underserved peripheries.
6. **Weights $(w_1, w_2, w_3)$, Demographic Blend $(\alpha_{\text{dens}}, \alpha_{\text{age}})$, and Baseline Floor $\varepsilon_{\text{base}}$**:
   - Top-level weights satisfy $w_1, w_2, w_3 \ge 0$ and $w_1 + w_2 + w_3 = 1$, and demographic weights default to $\alpha_{\text{dens}} = 0.65$, $\alpha_{\text{age}} = 0.35$ (falling back to $(1.0, 0.0)$ when neither `pop_age_norm` nor `pop_age_index` is supplied), making every factor's relative contribution transparent and auditable.
   - $\varepsilon_{\text{base}}$ (default `0.05`) ensures that if an industrial/highway corridor records real violent crimes ($\text{WeightedCrimes}_i > 0$) despite near-zero resident population and POIs, $D_i$ retains a small non-zero floor rather than collapsing strictly to zero.

### 3.2 Preset Re-Weighting Without Re-Running ETL
Each microzone carries the demand scalars `(weighted_crimes, pop_density_norm, pop_age_norm, circulation_poi_norm, vulnerability_norm)` (with `pop_age_norm` optional) alongside regional `pop_density` and `pop_age_index`. When `/plan` or `/rebalance` is invoked with a named preset carrying `(w_1, w_2, w_3)` (and optional demographic blend `(\alpha_{\text{dens}}, \alpha_{\text{age}})`), `solver-core` materializes $D_i$ and regional $D_r$ across 10,000 cells in $< 0.2\text{ ms}$.

### 3.3 Region Attention Weighting & Regional Metrics ($D_r$)
At the administrative region level $r \in R$:
- **Total Regional Attention Weight**: $D_r = \sum_{i \in r} D_i$ combines all microzone crime severity, population density (`pop_density` / `pop_density_norm`), age-risk exposure (`pop_age_index` / `pop_age_norm`), POI circulation, and socio-territorial vulnerability within $r$, weighting both regional equity deficit penalties $\lambda_2 \max(0, f_r - c_r(x)) \cdot D_r$ and demand-weighted regional KPIs ($c_r(x)$, $\overline{T}_{\text{resp}, r}(x)$).
- **Region Demographic & Risk Metrics**: ETL records region-level `pop_density` and population-weighted `pop_age_index` alongside aggregated `weighted_crimes_r = \sum_{i \in r} \text{WeightedCrimes}_i` and exposure-weighted `circulation_poi_norm` / `vulnerability_norm` summaries. These regional indicators surface in district equity diagnostics and optionally inform risk-adjusted regional floors $f_r$ (e.g., lifting $f_r$ when a region exhibits elevated `pop_age_index` and `vulnerability_norm`).

---

## 4. Probabilistic Coverage & Diminishing Returns

### 4.1 Pairwise Coverage Kernel $p_{ij,t}$
A unit of type $t \in \text{UnitType}$ stationed at Base Point $j \in J$ provides preventive deterrence and rapid-response coverage $p_{ij,t} \in [0, 1]$ to microzone $i \in I$ as a smooth decreasing function of road travel time $t_{ij,t}$:

$$p_{ij,t} = \begin{cases} 0 & \text{if } t_{ij,t} > T_{\max}(t) \text{ or doctrine forbids } t \text{ covering } i \text{ from } j, \\[6pt] p_{\max}(t) \cdot \dfrac{1}{1 + \exp\!\left(\kappa \cdot (t_{ij,t} - \tau_{\text{sla}}(t))\right)} & \text{otherwise.} \end{cases}$$

- $\tau_{\text{sla}}(t)$: Inflection response time (e.g., `5.0 min` for `StandardPatrol`, `4.0 min` for `MotoPatrol`), where coverage effectiveness is $0.5 \cdot p_{\max}(t)$.
- $p_{\max}(t) \in (0, 1)$ (default `0.85`–`0.92`): Reflects that even a co-located unit has non-zero ambient busy/visibility imperfection, keeping $1 - p_{ij,t} > 0$ cleanly bounded away from zero.
- $\kappa > 0$ (default `1.0 min⁻¹`): Controls steepness around the SLA target.

### 4.2 Multi-Unit Cumulative Saturation
Assuming independent coverage availability across $U_{\text{avail}}$ active patrol units positioned at $x = (x_u)_{u \in U_{\text{avail}}}$, the cumulative coverage of microzone $i$ is:

$$C_i(x) = 1 - \prod_{u \in U_{\text{avail}}} \left(1 - p_{i, x_u, \text{type}(u)}\right)$$

**Why this eliminates naive unit stacking automatically**:
Suppose a single unit at $t_{ij} = 1\text{ min}$ yields $p = 0.80$:
- **1st unit**: $C_i = 0.800$ (**$+80.0\%$** risk reduction)
- **2nd unit**: $C_i = 1 - 0.20^2 = 0.960$ (**$+16.0\%$** marginal gain — valuable backup redundancy in major hotspots)
- **3rd unit**: $C_i = 1 - 0.20^3 = 0.992$ (**$+3.2\%$** marginal gain)
- **5th unit**: $C_i = 1 - 0.20^5 = 0.99968$ (**$+0.03\%$** marginal gain — solver naturally prefers deploying the 5th unit elsewhere)

### 4.3 Expected Uncovered Risk & Effective Response Time
Citywide expected uncovered risk is the scalar sum:

$$\text{UncoveredRisk}(x) = \sum_{i \in I} D_i \cdot (1 - C_i(x)) = \sum_{i \in I} D_i \prod_{u \in U_{\text{avail}}} \left(1 - p_{i, x_u, \text{type}(u)}\right)$$

Total covered risk fraction is:

$$\text{PctRiskCovered}(x) = 100 \times \left(1 - \frac{\text{UncoveredRisk}(x)}{\sum_{i \in I} D_i}\right)$$

And demand-weighted **Mean First-Arrival Response Time** across covered/reachable microzones is reported as:

$$\overline{T}_{\text{resp}}(x) = \frac{\sum_{i \in I} D_i \cdot \min\!\left(T_{\text{pen}}, \; \min_{u \in U_{\text{avail}}} t_{i, x_u, \text{type}(u)}\right)}{\sum_{i \in I} D_i}$$

where $T_{\text{pen}}$ (e.g., `15.0 min`) caps unreached cells so mean response time remains well-defined even at $P = 1$.

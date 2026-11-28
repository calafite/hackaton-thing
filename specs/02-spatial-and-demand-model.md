# 02 — Spatial Discretization, Travel Time & Composite Demand Model

## 1. Decoupled Spatial Representation ($I$ vs. $J$)

A classic flaw in grid-based location models is forcing patrol units to stand at grid-cell centroids. In São Paulo, an H3 hexagon centroid frequently lands inside the Pinheiros River, on an impassable hillside roof cluster, inside a closed park, or mid-span on a limited-access expressway (*Marginal*).

PatrolOpt strictly separates **where demand is measured ($I$)** from **where units may stand ($J$)**:

### 1.1 Demand Microzones ($I$)
- **Geometry**: Uber **H3 hexagonal grid at resolution 9** (~174 m average edge length, ~0.105 km² cell area).
- **Role**: Captures fine-grained street-level variation in crime incidence, foot traffic, and social vulnerability without blurring block-scale hotspots across entire districts.
- **Attributes per microzone $i \in I$**:
  - `h3_index`: Canonical 64-bit H3 index string (e.g., `"89a8100c2abffff"`).
  - `region_id` ($r \in R$): Administrative macro-region ID (SSP-SP *Delegacia* district or PMESP Battalion sector).
  - `zone_tier`: `ZoneTier` (`RegularUrban`, `RestrictedRoad`, or `HighArmedRisk`).
  - Demand sub-components (`weighted_crimes`, `pop_density_norm`, `circulation_poi_norm`, `vulnerability_norm`) and resulting composite demand $D_i \ge 0$.

### 1.2 Candidate Base Points ($J$ — *Pontos-Base / PBs*)
- **Geometry**: Discrete point locations $(\text{lat}_j, \text{lon}_j)$ snapped directly to eligible nodes/edges of the **OpenStreetMap (OSM)** navigable street network.
- **Extraction Sources in ETL (`etl/sources/osm.py`)**:
  1. Primary and secondary road intersections (`highway IN ('primary', 'secondary', 'tertiary')`).
  2. High-visibility arterial pull-offs, public squares (*praças*), and transit terminal forecourts.
  3. **Enclave Perimeter Access Nodes**: Road entry/exit throats bordering `RestrictedRoad` or `HighArmedRisk` polygons (enabling perimeter containment and escape-route coverage).
  4. **Structural Chokepoints**: Bridge heads (*pontes sobre Tietê/Pinheiros*), viaduct ramps, and tunnel portals.
- **Pruning**: Locations inside hard physical exclusions (airports, military compounds, gated private industrial yards, expressway lanes without shoulders) are excluded during ETL construction.
- **Attributes per Base Point $j \in J$**:
  - `pb_id`: Dense integer index $0 \dots |J|-1$ in `solver-core` plus stable external string ID.
  - `lat`, `lon`, `region_id`, `zone_tier`, `is_perimeter_access: bool`.
  - `allowed_unit_types`: Bitmask/list of `UnitType` classes doctrinally permitted at $j$ (derived from `ZoneTier` + local road width/access rules).
  - `max_units`: Hard physical stacking capacity at $j$ (typically `1` or `2` for standard intersections; `2`–`4` for large staging plazas or tactical perimeter bases).

---

## 2. Road-Network Travel Time ($t_{ij}$ and $t_{jj'}$)

Euclidean distance is rejected for coverage modeling because rivers, rail corridors, hills, one-way arterial pairs, and viaducts distort straight-line proximity by up to $5\times$.

### 2.1 Precomputed Sparse Routing Matrices
Python ETL precomputes directional travel times (in **minutes**) using **OSRM** (`table` API) or **OSMnx / igraph** shortest-path routing with class-specific road speeds:

1. **Patrol-to-Demand Matrix ($t_{ij, \text{mode}}$)**:
   - Travel time in minutes from Base Point $j \in J$ to the nearest road-accessible snap point of microzone $i \in I$.
   - Stored **sparsely**: only pairs with $t_{ij} \le T_{\text{cutoff}}$ (e.g., $12\text{ min}$) are serialized into `instance.json`.
   - `MotoPatrol` optionally applies a congestion/lane-filtering speed multiplier $\alpha_{\text{moto}} \in [0.70, 0.85]$ on `t_ij` (or uses a dedicated two-wheeler speed profile) and can traverse `RestrictedRoad` segments where four-wheeled vehicles receive $t_{ij} = \infty$.
2. **Base-to-Base Reposition Matrix ($t_{jj'}$)**:
   - Road travel time in minutes from current Base Point $j \in J$ to target Base Point $j' \in J$, stored sparsely for pairs within `max_reposition_minutes_cap` (e.g., $\le 15\text{ min}$) to evaluate dynamic `/rebalance` movement costs.

> [!NOTE]
> **Offline Fallback Routing**: When neither an OSRM server nor cached OSM graph artefacts are present locally, `etl/sources/synthetic.py` builds a planar street-grid + barrier graph (simulating river bridges and steep *viela* edges) and computes exact Dijkstra road times over that synthetic graph, preserving realistic non-Euclidean barrier behavior in offline tests.

---

## 3. Composite Demand Index ($D_i$)

To prevent a single hyper-violent outlier microzone from starving the rest of the city while accounting for human exposure and social vulnerability, demand $D_i$ for each microzone $i \in I$ is defined as:

$$D_i = \underbrace{\ln\!\left(1 + \text{WeightedCrimes}_i\right)}_{\text{outlier dampening}} \times \left( w_1 \cdot \widehat{\text{PopDensity}}_i + w_2 \cdot \widehat{\text{CirculationPOI}}_i + w_3 \cdot \widehat{\text{Vulnerability}}_i + \varepsilon_{\text{base}} \right)$$

### 3.1 Input Components & Normalization
All contextual factors are normalized independently across $i \in I$ onto **$[0, 1]$** (using 99th-percentile Winsorized min-max scaling $\hat{z}_i = \min\!\left(1, \frac{z_i - z_{\min}}{P_{99}(z) - z_{\min}}\right)$ to prevent single data spikes from crushing variance):

1. **`WeightedCrimes_i` ($\ge 0$, unnormalized before $\ln$)**:
   $$\text{WeightedCrimes}_i = \sum_{k \in \mathcal{K}} \theta_k \cdot N_{i,k}$$
   where $N_{i,k}$ is the deduplicated count of SSP-SP *Boletins de Ocorrência* of offense nature $k$ inside H3 cell $i$ during the target shift window (e.g., night vs. daytime), and $\theta_k > 0$ is the severity weight (e.g., violent street robbery weighted higher than unattended property theft).
2. **`PopDensity_i` $\to \widehat{\text{PopDensity}}_i \in [0, 1]$**:
   Resident population per km² disaggregated from **IBGE Censo 2022** census tracts (*setores censitários*) onto H3 res-9 cells via areal interpolation.
3. **`CirculationPOI_i` $\to \widehat{\text{CirculationPOI}}_i \in [0, 1]$**:
   Ambient pedestrian/vehicular activity proxy built from **OpenStreetMap / GeoSampa POIs**: metro/CPTM/bus terminals, schools, hospitals, retail corridors, banks, and night-economy venues. Ensures commercial centers with low resident population (e.g., Sé/República daytime) receive realistic exposure weight.
4. **`Vulnerability_i` $\to \widehat{\text{Vulnerability}}_i \in [0, 1]$**:
   Socio-territorial vulnerability index derived from **GeoSampa / IPVS (Índice Paulista de Vulnerabilidade Social)** and urban infrastructure deficits, countering historical under-reporting bias in underserved peripheries.
5. **Weights $(w_1, w_2, w_3)$ and Baseline Floor $\varepsilon_{\text{base}}$**:
   - Weights satisfy $w_1, w_2, w_3 \ge 0$ and $w_1 + w_2 + w_3 = 1$, making their relative contribution immediately transparent and auditable.
   - $\varepsilon_{\text{base}}$ (default `0.05`) ensures that if an industrial/highway corridor records real violent crimes ($\text{WeightedCrimes}_i > 0$) despite near-zero resident population and POIs, $D_i$ retains a small non-zero floor rather than collapsing strictly to zero.

### 3.2 Preset Re-Weighting Without Re-Running ETL
`instance.json` ships the four per-cell scalars `(weighted_crimes, pop_density_norm, circulation_poi_norm, vulnerability_norm)`. When `/plan` or `/rebalance` is invoked with a named preset carrying `(w_1, w_2, w_3)`, `solver-core` materializes $D_i$ across 10,000 cells in $< 0.2\text{ ms}$.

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

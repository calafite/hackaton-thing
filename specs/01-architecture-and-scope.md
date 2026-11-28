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

Early exploratory designs considered modelling demand uncertainty via $K$ bootstrap/time-window scenarios (`(K, |I|)` weight matrices) with worst-case or Conditional Value-at-Risk (CVaR) objectives. PatrolOpt deliberately drops multi-scenario robust optimization to invest engineering budget into **operational doctrine, fleet sizing ($P^*$), and dynamic mid-shift redeployment**:

| Dimension | Multi-Scenario Stochastic / CVaR Approach | PatrolOpt Operational-Realism Architecture |
|---|---|---|
| **Evaluator Complexity** | $O(K \cdot |\mathcal{N}(j)|)$ array updates + $O(K)$ quickselect/sorting per candidate move | **$O(|\mathcal{N}(j)|)$ scalar float updates** (~20 cells $\to$ single `total_uncovered_risk` accumulator) |
| **Single-Move Speed in Rust** | Tens to hundreds of microseconds | **Sub-microsecond to low-microsecond** |
| **Shift Fleet Sizing ($P = 1 \dots P_{\max}$)** | Too costly for interactive full-curve sweeps | **Full efficiency frontier computed in $< 100\text{ ms}$** |
| **Mid-Shift Incident Response** | Static pre-shift plan only | **Real-time `/rebalance` with movement hysteresis** |
| **Defensibility Before Judges** | Abstract statistical machinery opaque to public-security practitioners | Directly addresses doctrine, SLA justification, fleet budget sizing, and live dispatch reality |

Demand variability and unit contention are still captured cleanly—without scenario matrices—through:
1. **Log-dampened Composite Demand ($D_i$)** combining crime severity with population, footfall/POIs, and vulnerability.
2. **Probabilistic diminishing-returns coverage** $C_i(x) = 1 - \prod (1 - p_{ij,t})$, which inherently rewards overlapping backup coverage in high-demand areas while saturating smoothly.
3. **Explicit mid-shift incident state transitions** (`Available` $\leftrightarrow$ `BusyOnIncident`) handled dynamically via `/rebalance`.

---

## 3. Target Geography & Data Ecosystem: São Paulo

PatrolOpt targets the **Municipality of São Paulo**, combining public state/municipal open data with street-network routing:

```mermaid
flowchart LR
    SSP["SSP-SP Transparência\n(Geocoded B.O.s)"] --> ETL["Python ETL Pipeline\n(etl/pipeline.py)"]
    DADOS["dadoscrimesp.com.br\n(Delegacias + Censo 2022)"] --> ETL
    GEO["GeoSampa\n(Vulnerability + Slope/Vielas)"] --> ETL
    OSM["OpenStreetMap + OSRM\n(PBs + Road Travel Times t_ij)"] --> ETL
    SYN["Synthetic Fallback\n(etl/sources/synthetic.py)"] -. "Loud fallback if\noffline / missing" .-> ETL

    ETL --> INST["Versioned Artefact\ninstance.json (schema: 1)"]
    INST --> CORE["Rust solver-core\n(/plan & /rebalance)"]
    INST --> ORACLE["SciPy/HiGHS MILP Oracle\n(etl/oracle.py)"]
    CORE --> WEB["React + MapLibre UI\n(3 Named Presets)"]
```

Why São Paulo's urban geography makes road-network travel time and `ZoneTier` essential:
- **Hard Physical Barriers**: The Tietê and Pinheiros rivers, Marginal expressways, surface rail lines (CPTM), and viaducts create severe asymmetry where two points 300 m apart in Euclidean distance require 6–12 minutes of road travel.
- **Heterogeneous Urban Fabric**: Dense vertical commercial corridors (Paulista, Centro, Faria Lima/Pinheiros) sit directly adjacent to steep peripheral hillside networks and informal settlements (*vielas* in Paraisópolis, Heliópolis, Brasilândia, Capão Redondo) with starkly different road accessibility and policing doctrine requirements.
- **Administrative Partition ($R$)**: SSP-SP *Distritos Policiais (DPs)* and PMESP Battalion/Company boundaries provide a natural partition for auditing historical under-coverage and enforcing territorial equity floors.

### Offline Execution Guarantee
Per [AGENTS.md](../AGENTS.md), every test suite and demo workflow must run **100% offline**. Whenever raw SSP-SP exports or an OSRM server are absent, `etl/pipeline.py` logs an explicit warning detailing which external inputs were unavailable and invokes `etl/sources/synthetic.py` to generate a realistic seeded synthetic São Paulo-like topology (complete with river/highway barriers, high-risk enclaves, steep *viela* zones, H3 cells, and road-graph Base Points).

---

## 4. Hackathon MVP Guardrails (Pitfalls to Avoid)

To ensure clean execution, fast verification, and maximum impact during live judging, the MVP enforces three strict scope guardrails:

> [!WARNING]
> **Guardrail 1 — Cap Unit Taxonomy at 3 Archetypal Classes**
> Do **not** model 15–20 specialized police divisions. Restrict `UnitType` to three distinct operational archetypes—`StandardPatrol` (*Radiopatrulha*), `MotoPatrol` (*Motopatrulha*), and `TacticalUnit` (*Unidade Tática*)—each differentiated by per-shift cost, travel-time coverage curve, `allowed_zone_tiers`, and `min_paired_units`. Three types prove the entire doctrinal engine without combinatorial UI clutter.

- **Guardrail 2 — Named UI Operational Presets Over Raw Sliders**:
  Exposing 10 raw Greek-letter sliders ($w_1, w_2, w_3, \lambda_1, \lambda_2, \lambda_{\text{dist}}, \lambda_{\text{switch}}$, SLA cutoffs) overwhelms judges and invites misconfigured live demos. The frontend surfaces **3 named operational profiles** (*Stable / Low Movement*, *Balanced*, *Maximum Response*), detailed in [06-engine-api-and-ui-presets.md](06-engine-api-and-ui-presets.md), while keeping raw weights accessible in the underlying API schema for automated benchmarks.
- **Guardrail 3 — Single Source of Optimization Truth (`solver-core`)**:
  Neither Python (`etl/`) nor TypeScript (`web/`) may implement placement, sizing, or rebalancing heuristics. Python only prepares versioned `instance.json` artefacts and runs the offline `scipy.optimize.milp` optimality-gap oracle; React only renders server responses and dispatches `/plan` and `/rebalance` requests.

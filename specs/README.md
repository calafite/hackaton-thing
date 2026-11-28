# PatrolOpt Technical Specifications

Living specification suite for **PatrolOpt** — an operational decision-support and optimization engine for police fleet sizing, doctrinal base-point positioning, and dynamic mid-shift coverage maintenance in **São Paulo (SSP-SP + OpenStreetMap)**.

> [!NOTE]
> These specifications define the greenfield target system prior to implementation. Top-level repository rules live in [AGENTS.md](../AGENTS.md) and the executive architectural summary lives in [ARCHITECTURE.md](../ARCHITECTURE.md). All optimization math and search heuristics execute strictly inside `solver-core` (Rust); Python (`etl/`) owns offline/batch data ingestion and the MILP gap oracle; React (`web/`) owns visualization and preset selection.

---

## Specification Map

| ID | Document | Core Responsibilities & Contents |
|---|---|---|
| **01** | [01-architecture-and-scope.md](01-architecture-and-scope.md) | Problem framing ("High-Risk Enclave Problem"), rationale for pivoting from multi-scenario CVaR to operational doctrine & dynamic redeployment, `TimeWindow` $\to$ `ResolvedProblem` architectural separation, São Paulo data context, and hackathon MVP guardrails. |
| **02** | [02-spatial-and-demand-model.md](02-spatial-and-demand-model.md) | Spatial decoupling between H3 res-9 demand microzones ($I$) and OSM Candidate Base Points ($J$), OSRM/OSMnx road travel-time matrices ($t_{ij}, t_{jj'}$), Composite Demand Index ($D_i$), and probabilistic saturation coverage $1 - \prod(1 - p_{ij,t})$. |
| **03** | [03-operational-doctrine.md](03-operational-doctrine.md) | Policing doctrine rules: `ZoneTier` accessibility/risk tiers, 3-class `UnitType` catalog, perimeter containment vs. interior entry, tactical force pairing (`min_paired_units >= 2`), `max_units` stacking caps, and regional equity floors. |
| **04** | [04-fleet-sizing-and-shift-planning.md](04-fleet-sizing-and-shift-planning.md) | Shift planning formulation: marginal cost-benefit objective, sub-100 ms incremental efficiency frontier ($P = 1 \dots P_{\max}$), SLA gating, and diminishing-returns "elbow" detection for optimal $P^*$. |
| **05** | [05-dynamic-redeployment.md](05-dynamic-redeployment.md) | Mid-shift dynamic coverage maintenance: `Available` vs. `BusyOnIncident` state machine, coverage-hole metrics, anti-ping-pong movement hysteresis ($\lambda_{\text{dist}}, \lambda_{\text{switch}}$), and the 3 hard relocation constraints. |
| **06** | [06-engine-api-and-ui-presets.md](06-engine-api-and-ui-presets.md) | Rust `solver-core` $O(|\mathcal{N}(j)|)$ scalar delta evaluation, search heuristics, HiGHS convex outer-approximation MILP oracle (`etl/oracle.py`), `"schema": 1` JSON payloads for `POST /plan` and `POST /rebalance`, and the 3 named UI presets. |

---

## Canonical Domain Glossary (English $\leftrightarrow$ Brazilian Public Security)

To keep Rust types, Python ETL fields, TypeScript interfaces, and pitches to Brazilian hackathon judges aligned, all tiers use the English identifiers below mapped to standard São Paulo / Brazilian policing terminology:

| Spec / Code Identifier | Domain Concept (PT-BR) | Definition in PatrolOpt |
|---|---|---|
| `DemandMicrozone` ($i \in I$) | *Microzona de Demanda* | H3 resolution-9 hexagon (~175 m edge) carrying composite risk demand $D_i$. |
| `BasePoint` / `pb` ($j \in J$) | *Ponto-Base (PB) / Ponto de Estacionamento* | Real OSM street-network location where patrol units can legally and physically stand. |
| `Region` ($r \in R$) | *Área de Delegacia (DP / SSP-SP) ou Setor de Batalhão/Cia (PMESP)* | Administrative macro-zone used for territorial equity floors and per-region reporting. |
| `ZoneTier::RegularUrban` | *Urbana Regular* | Standard paved street network accessible to all patrol unit types. |
| `ZoneTier::RestrictedRoad` | *Restrita Viária (vielas, escadarias, alta declividade)* | Narrow alleys or steep terrain inaccessible to 4-wheeled patrol cars; accessible to `MotoPatrol` or covered from adjacent perimeter PBs. |
| `ZoneTier::HighArmedRisk` | *Alto Risco Armado* | High-confrontation enclave where doctrine prohibits isolated `StandardPatrol` entry; contained via perimeter PBs or entered only by paired `TacticalUnit` teams. |
| `UnitType::StandardPatrol` | *Radiopatrulha (RP / Viatura Convencional)* | Standard 2-officer 4-wheeled patrol vehicle; workhorse of preventive coverage in `RegularUrban`. |
| `UnitType::MotoPatrol` | *Motopatrulha (ex: ROCAM)* | Agile motorcycle patrol capable of faster urban transit and `RestrictedRoad` access. |
| `UnitType::TacticalUnit` | *Unidade Tática / Força Tática / BAEP / ROTA* | Reinforced tactical vehicle/squad permitted in `HighArmedRisk` zones when deployed in pairs (`min_paired_units >= 2`). |
| `UnitState::Available` | *Disponível (em patrulhamento / PB)* | Unit actively stationed at a Base Point generating preventive coverage. |
| `UnitState::BusyOnIncident` | *Em Ocorrência (empenhada)* | Unit dispatched to an active call; locked until `release_eta` and contributing zero preventive coverage. |
| `TimeWindow` ($w \in \mathcal{W}$) | *Turno / Janela Horária Operacional* | Discrete diurnal operational slice (e.g., `morning_06_12`, `afternoon_12_18`, `evening_18_00`, `late_night_00_06`) slicing SSP-SP `HORA_OCORRENCIA` crime intensity, diurnal urban circulation POIs, and São Paulo rush-hour vs. late-night travel times $t_{ij}(w), t_{jj'}(w)$; resolved into a flat `ResolvedProblem` in `solver-core` prior to search. |
| `WeightedCrimes` | *Crimes Ponderados (B.O.s SSP-SP)* | Deduplicated SSP-SP *Boletins de Ocorrência* weighted by offense severity/urgency (sliced per active `TimeWindow` when `HORA_OCORRENCIA` windows are enabled). |

---

## Open Decisions & Extensibility Backlog

As additional specification notes are added, the items below track parameter choices to lock down before or during ETL/UI implementation:

- [ ] **SSP-SP Offense Severity Weights**: Exact numerical weights across *naturezas* (e.g., *roubo de veículo*, *roubo de transeunte/celular*, *furto*, *latrocínio*) and fallback handling for missing or `00:00`-defaulted `HORA_OCORRENCIA` timestamps.
- [ ] **`TimeWindow` Partition & Traffic Congestion Profiles**: Finalize canonical window boundaries (`morning_06_12`, `afternoon_12_18`, `evening_18_00`, `late_night_00_06` vs. PMESP patrol shift rosters and weekday/weekend splits), diurnal `CirculationPOI` multipliers (daytime office/transit vs. evening nightlife/residential exposure), and São Paulo peak vs. off-peak congestion multipliers on $t_{ij}(w), t_{jj'}(w)$ (versus precomputed multi-profile OSRM matrices).
- [ ] **Coverage Kernel Calibration ($p_{ij,t}$)**: Choice between logistic S-curve decay vs. piecewise exponential decay over road travel time $t_{ij}(w)$, and exact cutoff minutes per `UnitType`.
- [ ] **Pilot Study Bounding Box in São Paulo**: Whether the default live demo instance covers the entire municipality of São Paulo (~3,300 H3 res-9 hexes at city scale is actually ~10,000–14,000 hexes for all 1,521 km², or ~2,500–4,000 hexes for Expanded Center + South/West/East corridor) vs. selectable sub-command zones.
- [ ] **Fleet Composition Rule in `/plan`**: When sweeping $P = 1 \dots P_{\max}$, whether unit mix follows a fixed doctrinal ratio (e.g., 70% `StandardPatrol`, 20% `MotoPatrol`, 10% `TacticalUnit`), optimizes over an available garage pool per type, or optimizes homogeneous `StandardPatrol` baseline with optional tactical/moto pools. *(Both pool-bounded and ratio-scheduled modes are supported by the schema in Spec 04 & Spec 06.)*
- [ ] **Cross-Shift `TimeWindow` Handover Coupling**: Whether consecutive shift planning simply passes pre-committed `busy_units` from the outgoing shift or also applies soft Base-Point continuity penalties to avoid unnecessary shift-change relocations.

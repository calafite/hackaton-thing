# ARCHITECTURE.md

Design document for the security-resource placement optimiser. Audience:
contributors and hackathon judges who want the model, the algorithm choices,
and why they were made. Companion to `AGENTS.md` (workflow/conventions).

## 1. Problem statement

Given historical crime data for a metropolitan region, choose the positions of
`p` scarce security resources (patrol cars, foot officers, mobile posts) from a
set of candidate stand locations, so that:

1. covered crime demand is maximised (a demand node is covered if a resource
   stands within response radius `S`);
2. coverage is **equitable** across administrative regions — the motivating
   observation is that current deployment leaves some districts over-policed
   and others severely under-covered;
3. all placement constraints are respected — units may only stand at eligible
   sites (road-accessible, permitted parking, per-site capacity).

This is the **Maximal Covering Location Problem** (MCLP, Church & ReVelle
1974) — sometimes loosely called the "maximum coverage" or "maximum covering
area" problem — specialised to police deployment, where it appears in the
literature as the Police Patrol Area Covering model (PPAC, Curtin et al. 2010)
and police vehicle location–allocation (Curtin et al.; Adler et al.).

### Formal model (base MCLP)

```
I : demand nodes, weight a_i >= 0 (expected incident intensity)
J : candidate sites (eligible only — constraints are enforced by pruning J)
d_ij: travel distance demand i <-> site j
N_i = { j in J : d_ij <= S }          coverage set of demand i
p   : number of resources to place

max  Σ_i a_i · y_i
s.t. y_i <= Σ_{j in N_i} x_j          i ∈ I
     Σ_j x_j = p
     x_j ∈ {0,1}, y_i ∈ {0,1}
```

NP-hard → exact methods only feasible for small/downsampled instances; the
production solver is a metaheuristic (§4), and a MIP on a reduced instance
serves as the optimality-gap oracle (§6).

### Extension 1 — equity (primary requirement)

Partition `I` into regions `r ∈ R` (delegacia districts). Let
`c_r = (Σ_{i∈r} a_i y_i) / (Σ_{i∈r} a_i)` be the covered fraction of region
`r`. Plain MCLP ignores `c_r` entirely and will happily leave a low-demand
region at 0%.

Design choice: a **soft floor + maximin penalty** added to the objective,
rather than hard constraints:

```
max  Σ_i a_i·y_i  +  λ₁·min_r c_r  −  λ₂·Σ_r max(0, f_r − c_r)·A_r
```

- `f_r`: target floor for region `r` (e.g. city-wide mean coverage, or a
  flat 60%); `A_r` = total demand of `r` normalises the penalty.
- `λ₁` lifts the worst-off region (maximin/leximin flavour — cf. fairness in
  MCLP via OWA/α-fairness, Marín et al., *Computers & OR* 2023); `λ₂` prices
  any region falling below its floor.
- Rationale: hard per-region floors can render the problem infeasible and
  fight the covering structure inside a local search; penalties degrade
  gracefully and give the demo a tunable "equity dial". The ruin/recreate
  step additionally biases insertion toward deficit regions (§4).

### Extension 2 — stochastic demand (planned)

Historical BO counts are a sample, not the true intensity. Demand is modelled
as `K` scenarios `ω` (e.g. weekend-night vs weekday-day time windows, or
Poisson bootstrap resamples of the aggregate) with probabilities `p_ω`.

- **Expected coverage**: `Σ_ω p_ω Σ_i a_i^ω y_i` collapses to the base model
  with weights `ã_i = Σ_ω p_ω a_i^ω` — free, so it is the default.
- **Robust coverage**: `max min_ω Σ_i a_i^ω y_i` (maximin across scenarios) —
  a distinct objective implemented in the scenario-aware evaluator; keeps the
  same neighbourhood structure.
- **Busy units** (stretch): MEXCLP-style expected coverage (Daskin 1983) —
  if `q` is the probability a unit is busy, a node with `k` covering units is
  covered with probability `1 − q^k`. Nonlinear but still incrementally
  evaluable; adds the realism that two cars in one hotspot ≠ two cars
  covering distinct areas.

Scenario representation is a `(K, |I|)` weight matrix so all variants share
evaluator plumbing.

## 2. Data layer

| Source | Content | Use |
|---|---|---|
| SSP-SP Transparência | geocoded BOs (veículo/celular theft, `SPDadosCriminais_YYYY.xlsx`, 2015+) | primary demand layer — incident lat/lon |
| dadoscrimesp.com.br (CC BY-SA) | monthly counts per delegacia since 2002, delegacia GeoJSON areas, Censo-2022 population | region partition `R`, per-region totals, rates |
| GeoSampa | district/police-area polygons | fallback `R`, exclusion overlays |
| SPSafe (HuggingFace) | cleaned SSP ETL 2003–2022 | fallback if raw SSP unavailable |

Known pitfalls (documented where handled):

- SSP categories overlap (a BO can appear in several natures; victim counts
  mix with occurrence counts) — deduplicate by BO id; document chosen
  natures. Never sum categories blindly.
- Geocoding is incomplete/noisy — drop points outside the region polygon;
  log the drop rate.
- Coverage ≠ actual deployment data — the "current allocation" baseline is a
  heuristic stand-in (delegacia HQ locations + uniform spread), flagged as such.

**Synthetic fallback** (`data/synthetic.py`): generates a plausible demand
field (mixture of hotspots + background, seeded) plus a street-grid candidate
set and exclusion zones. Required so the pipeline, tests, and demo run fully
offline. Fallback is always announced loudly (pipeline logs a prominent
warning when real data is unavailable).

### Demand construction

1. Load incidents, filter by region polygon + time window + crime natures.
2. Aggregate to demand nodes: hexbin/grid cells or clustering centroids with
   `a_i` = incident count (or forecast intensity if a forecasting step lands).
3. Scenario matrix `a_i^ω` by slicing the same data along time windows.

### Candidate sites `J`

Default: street-intersection-style grid / delegacia-area centroids sampled at
~S/2 spacing, minus **exclusion zones** ( polygons where units may not stand:
airports, military, private estates — configurable layer). Constraints are
enforced by construction: ineligible locations never enter `J`, so every
solver output is feasible by invariant.

## 3. Distance

Demo tier: haversine × circuity factor (~1.3) — honest approximation, near-zero
cost. Upgrade path: precomputed OD matrix over the OSM road network (OSMnx)
behind the same `DistanceMatrix` interface; cache to `data/processed/`. Coverage
sets `N_i` are materialised once as a boolean `(I, J)` matrix `C`.

## 4. Solver architecture

```
Solution = solve(problem, rng, budget)   # one uniform interface

greedy(problem, rng) -> Solution          # construction
swap_search(solution) -> Solution         # Teitz–Bart vertex substitution, delta-evaluated
ils(problem, rng, budget)                 # perturb + swap_search + accept
ruin_recreate(problem, rng, budget)       # LNS: remove k sites, greedy-reinsert + swap_search
sa(problem, rng, budget)                  # single-swap moves, Metropolis cooling
exact(problem_small) -> Solution          # scipy milp (HiGHS) — gap oracle only
```

Solver contract: pure, seeded, returns `Solution(sites, objective, meta)`
with `meta` carrying iterations, history of best objective, wall time.

### Local search — the engine everything shares

Teitz–Bart (1968) vertex substitution: repeatedly swap one open site for one
closed site while improvement exists. All metaheuristics call it.

**Delta evaluation** is the performance-critical detail (cf. Resende &
Werneck's fast swap for p-median). Maintain `cnt[i]` = number of open sites
covering demand `i`. Removing `j` uncovers exactly `{i ∈ N_j : cnt[i] = 1}`;
inserting `k` then covers `{i ∈ N_k : cnt[i] = 0 after removal}`. Each
candidate swap is therefore evaluated over `N_j ∪ N_k` via boolean ops on `C`
— vectorised over all candidate `k` for a fixed `j` in a few numpy passes;
no full re-evaluation. The equity penalty changes by region, so per-region
covered sums are maintained alongside `cnt`. This is the one place where a
short comment in code explaining the invariant is required.

### Metaheuristics

- **ILS**: perturbation = relocate `q` sites (q adapts down on success, up on
  failure — poor man's AILS; cf. Maximo & Nascimento, *ITOR* 2024);
  local search = `swap_search`; acceptance = restart-from-best / SA-lite.
- **Ruin & Recreate** (Schrimpf et al. 2000): ruin removes a *geographically
  coherent* subset (e.g. all sites within a random disk, or the `k` sites
  contributing least to marginal coverage); recreate reinserts greedily
  biased toward deficit regions, then `swap_search` polishes; acceptance =
  SA/threshold-accepting. For covering problems, coherent ruin escapes local
  optima that random single swaps cannot.
- **SA**: plain Metropolis over single swaps — baseline sanity check, mostly
  for the demo's "compare algorithms" view.

`greedy` gives deterministic construction; multi-start randomised greedy
provides diverse seeds.

## 5. Module responsibilities

| Module | Owns | Does not |
|---|---|---|
| `model/` | `Problem`, `Solution`, `Scenario`, constraint types, objective evaluators | I/O, search |
| `data/` | loaders → `Problem` parts; synthetic fallback | optimisation |
| `solvers/` | search only; depend on `model` interfaces | data access, plotting |
| `eval/` | metrics on `(Problem, Solution)`: coverage %, per-region table, worst-region, Gini, gap vs exact | search |
| `pipeline.py` | orchestration + CLI | algorithm internals |
| `demo/` | map/plots over saved artefacts | solver logic |

Dependency direction is strictly `demo → eval/pipeline → solvers → model ← data`.

## 6. Validation strategy

1. **Invariants** (unit tests): `|sites| = p`, distinct, all eligible;
   reported coverage equals brute-force recompute from `C`.
2. **Gap vs exact**: HiGHS MIP solves a downsampled instance (~200 demands ×
   100 sites) to optimality; tests assert heuristic gap ≤ small bound and
   benchmarks print it. This is the only honest quality claim we can make —
   never state "optimal".
3. **Reproducibility**: seeded runs deterministic.
4. **Sanity**: greedy ≥ random; equity penalty actually lifts `min_r c_r` vs
   λ=0 on a fixed instance (regression test with stored baseline numbers).

## 7. Demo story

Map view: demand heatmap → candidate sites → chosen sites with coverage
circles; choropleth of `c_r` per delegacia; side-by-side "current-like
baseline vs optimised" with the coverage + worst-region numbers; λ slider to
show the coverage/equity trade-off; algorithm comparison panel
(greedy/ILS/R&R vs MIP gap). Static folium HTML fallback if streamlit is too
heavy on demo day.

## 8. Design decisions log

| Decision | Why | Trade-off |
|---|---|---|
| Heuristic-first (ILS/R&R) | MCLP NP-hard; instance sizes (10⁴ demands × 10³ sites) infeasible for MIP | no optimality certificate → mitigated by MIP gap oracle on small instances |
| Equity as penalty, not hard floor | hard floors → infeasibility; penalties tune smoothly for demo | must calibrate λ; recorded per-instance |
| Haversine × 1.3 distances | zero-cost, adequate for coverage radius ~km | under/over-covers near barriers; OSMnx upgrade path documented |
| Exclusion by pruning `J` | feasibility becomes a type invariant | cannot express "site forbidden only for some unit types" without typed `J` — noted if multi-type lands |
| Python + numpy | team fluency, fastest hackathon path to a credible delta-evaluated search | slower than Rust/Java; bounded by vectorised deltas — revisit only if profiling says so |

## 9. References

- Church & ReVelle (1974), *The maximal covering location problem* — base model.
- Daskin (1983), *A maximum expected covering location model* (MEXCLP) — busy-fraction extension.
- Teitz & Bart (1968), *Heuristic methods for estimating the generalized vertex median* — swap local search.
- Resende & Werneck (2004), *On the implementation of a swap-based local search for the p-median problem* — fast delta evaluation.
- Schrimpf, Schneider, Stamm-Wilbrandt & Dueck (2000), *Record breaking optimization results using the ruin and recreate principle* — LNS.
- Maximo & Nascimento (2024), *A hybrid adaptive ILS for the MCLP* (ITOR; code: github.com/vinymax10/AILS-MCLP) — adaptive perturbation.
- Curtin, Hayslett-McCall & Qiu (2010), *Determining optimal police patrol areas with maximal covering and backup covering models* — policing formulation.
- Marín et al. (2023), *Fairness in maximal covering location problems* (Computers & OR); and *Service allocation equity in location coverage analytics* (EJOR 2023) — equity objectives.
- SSP-SP Transparência portal; dadoscrimesp.com.br; SPSafe dataset — data sources (§2).

# AGENTS.md

Instructions for agents and contributors working on this repository.

## Project

**PatrolOpt** (working name): an operational decision-support and optimisation
system that sizes, positions, and dynamically rebalances scarce security
resources (`StandardPatrol` cars, `MotoPatrol` motorcycles, `TacticalUnit`
teams) using historical crime statistics — primarily SSP-SP *boletins de
ocorrência* data combined with urban context — subject to policing doctrine
(`ZoneTier` access rules, perimeter containment, tactical pairing, per-site
caps) and an explicit territorial equity objective across administrative
sectors.

Read [ARCHITECTURE.md](ARCHITECTURE.md) and [specs/README.md](specs/README.md)
before making non-trivial changes — they contain the formal mathematical
models, policing doctrine constraints, fleet-sizing and dynamic-redeployment
formulations, and the versioned JSON contract between tiers.

## Stack

Three tiers, one solver implementation:

| Tier | Tech | Role |
|---|---|---|
| `solver/` | Rust (stable), workspace: `solver-core` lib + `solver-api` / `solver-cli` bins | all model, doctrine, fleet-sizing & dynamic rebalance search code; `axum` HTTP API + CLI mode |
| `etl/` | Python >= 3.11: `pandas`, `geopandas`, `h3`, `osmnx` (optional offline fallback), `scipy` (MIP oracle), `pytest`, `ruff` | data acquisition/cleaning → H3 demand & OSM Base Point instance artefacts; MILP gap oracle |
| `web/` | React + TypeScript + Vite; MapLibre GL or react-leaflet | demo UI & named operational presets only — no optimisation logic |

Hard rule: **no optimisation logic outside `solver-core`**. Python and the
frontend only produce/consume the versioned instance, fleet-state, and solution
schemas.

Suggested solver deps: `serde`/`serde_json`, `rand` + `rand_chacha` or
`SmallRng` (seeded), `fixedbitset` or `smallvec` (reachability masks & sparse
neighbour lists), `axum`, `tokio`, `clap`, `thiserror`, `tracing`. Keep the
list tight; justify additions in `ARCHITECTURE.md` §8.

## Commands

```bash
# One-time Python setup (no uv on this machine — plain venv + pip)
python3 -m venv .venv && .venv/bin/pip install -e ".[dev]"

# Rust solver (workspace lives in solver/) — run all before committing
cd solver && cargo fmt --check
cd solver && cargo clippy --workspace --all-targets -- -D warnings
cd solver && cargo test --workspace
cd solver && cargo run -p solver-api -- --port 8080
cd solver && cargo run -p solver-api -- plan --instance ../data/processed/instance.json --algo ils --p-max 30 --budget 100ms --seed 1
cd solver && cargo run -p solver-api -- rebalance --instance ../data/processed/instance.json --state ../data/processed/fleet_state.json --preset balanced --seed 1

# Python ETL — run all before committing
.venv/bin/pytest -q
.venv/bin/ruff check etl tests-contract
.venv/bin/python -m etl.pipeline --shift all --routing haversine --out data/processed/instance.json
.venv/bin/python -m etl.oracle --instance data/processed/instance.small.json   # MIP gap

# Frontend
npm --prefix web install && npm --prefix web run dev     # http://localhost:5173
npm --prefix web run lint && npm --prefix web run build
```

If a command above does not exist yet, implement it rather than changing the
documented interface; update this file only if the interface genuinely changes.

## Layout

```
solver/
  Cargo.toml              workspace root
  solver-core/            pure lib: model types, doctrine, evaluators, solvers
    src/{model,eval,solvers}/...
  solver-api/             axum server (/plan, /rebalance, /healthz) + CLI binary
etl/
  pipeline.py             download/process → instance artefact (CLI)
  sources/{ssp_sp,dadoscrimesp,geosampa,osm,synthetic}.py
  oracle.py               scipy.optimize.milp outer-approximation baseline on small instances
  tests/
web/                      Vite + React + TS app
  src/{components,pages,api,presets}/...
data/
  raw/                    downloaded source files (gitignored, never committed)
  processed/              instance.* artefacts, cached OD travel-time matrices (gitignored)
schemas/                  instance, plan, and rebalance JSON schemas (versioned)
specs/                    deep-dive domain, math, doctrine, API & UI specifications
tests-contract/           cross-language schema round-trip tests
```

## Conventions

- **Naming**: follow the established language convention — Rust uses
  `snake_case` fns/vars and `PascalCase` types; Python `snake_case` /
  `PascalCase`; TS uses `camelCase`/`PascalCase`. Short, descriptive names.
  `SCREAMING_SNAKE_CASE` for constants everywhere.
- **Purity**: `solver-core` is pure over `&Problem` (and `&FleetState` for
  redeployment) — no I/O, no globals, no geographic routing. All randomness
  flows through an explicitly seeded RNG passed by the caller; results must be
  reproducible given `(instance, seed, budget)`.
- **Contract**: `schemas/` JSON schemas are the single source of truth for
  the instance/plan/rebalance formats (`"schema": N` field required). Changing
  them bumps the version and updates `specs/06-engine-api-and-ui-presets.md`
  plus the contract tests — never drift silently.
- **Types**: `Problem`, `Solution`, `Doctrine`, `FleetState` are non-trivial
  types with enforced invariants (a `Solution` assigns every deployed typed
  unit to an eligible Base Point index respecting `allowed_unit_types`,
  per-site/per-region `max_units` caps, and `min_paired_units >= 2` tactical
  pairing — checked on construction in Rust, validated at the API edge).
- **Failures**: degrade loudly. If a data source or OSRM router is unavailable,
  log a clear warning stating what was lost and fall back to the offline
  generator (`etl/sources/synthetic.py`) — never silently substitute data. API
  errors are structured `{error:{code, message}}`; never swallow exceptions.
- **Comments**: only contracts, invariants, non-obvious math (e.g. incremental
  scalar delta evaluation over `uncovered[cell]` or log-domain MILP cuts), or
  difficult details. No narrated progress comments.
- **Dependencies**: verify a crate/library is already in `Cargo.toml` /
  `pyproject.toml` before importing. Prefer stdlib/first-party solutions.

## Data rules

- Raw SSP-SP exports and any row-level BO data live in `data/raw/` and are
  **gitignored** — incident-level records must not be committed. Only
  aggregate/derived artefacts may be committed, and only if small and
  non-sensitive.
- Data sources, licences, and known pitfalls (e.g. double-counting categories
  in SSP data) are documented in `ARCHITECTURE.md` §3 and
  `specs/02-spatial-and-demand-model.md` — keep them current.
- ETL and tests must run fully offline via `etl/sources/synthetic.py`.

## Workflow

1. Check `git status` first; never overwrite uncommitted user changes.
2. Non-trivial work: agree the design against `ARCHITECTURE.md` and `specs/`
   first; update the docs if the design changes.
3. Bug fixes: write a failing test first, then fix, then confirm green.
4. Solver changes must re-run the MIP-gap benchmark; record the gap.
5. Commit in atomic units with clear messages; never commit broken states.

## Verification checklist (before "done")

- [ ] `cargo test`, `cargo clippy -D warnings`, `cargo fmt --check` green.
- [ ] `pytest`, `ruff check` green for ETL changes.
- [ ] Solver invariants tested: all units placed at doctrinally eligible Base
      Points, `max_units` and `min_paired_units >= 2` respected, incremental
      coverage/objective matches brute-force recomputation on a small instance.
- [ ] Contract tests pass if `schemas/` touched.
- [ ] Reproducibility: same seed → identical allocation, sizing curve, and
      rebalance moves.
- [ ] Gap vs MIP oracle recorded for heuristic changes.

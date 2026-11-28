# AGENTS.md

Instructions for agents and contributors working on this repository.

## Project

**PatrolOpt** (working name): an optimisation system that recommends where to
position scarce security resources (patrol cars, foot officers, mobile posts)
using historical crime statistics — primarily SSP-SP *boletins de ocorrência*
data — subject to operational constraints (e.g. sites where units may not
stand/park), with an explicit equity objective: correcting the current
imbalance in which some districts are over-policed while others lack coverage.

Read `ARCHITECTURE.md` before making non-trivial changes — it contains the
formal model (equity-extended MCLP), the instance-schema contract between
tiers, and the rationale behind design decisions.

## Stack

Three tiers, one solver implementation:

| Tier | Tech | Role |
|---|---|---|
| `solver/` | Rust (stable), workspace: `solver-core` lib + `solver-api` bin | all model & search code; `axum` HTTP API + CLI mode |
| `etl/` | Python >= 3.11: `pandas`, `geopandas`, `scipy` (MIP oracle), `pytest`, `ruff` | data acquisition/cleaning → instance artefacts; gap oracle |
| `web/` | React + TypeScript + Vite; MapLibre GL or react-leaflet | demo UI only — no optimisation logic |

Hard rule: **no optimisation logic outside `solver-core`**. Python and the
frontend only produce/consume the versioned instance/solution schema.

Suggested solver deps: `serde`/`serde_json`, `rand` + `rand_chacha` or
`SmallRng` (seeded), `bitvec` or `fixedbitset` (coverage bitsets), `axum`,
`tokio`, `clap`, `thiserror`, `tracing`. Keep the list tight; justify
additions in `ARCHITECTURE.md` §8.

## Commands

```bash
# One-time Python setup (no uv on this machine — plain venv + pip)
python3 -m venv .venv && .venv/bin/pip install -e ".[dev]"

# Rust solver (workspace lives in solver/) — run all before committing
cd solver && cargo fmt --check
cd solver && cargo clippy --workspace --all-targets -- -D warnings
cd solver && cargo test --workspace
cd solver && cargo run -p solver-api -- --port 8080
cd solver && cargo run -p solver-api -- solve --instance ../data/processed/instance.json --algo ils --budget 60s --seed 1

# Python ETL — run all before committing
.venv/bin/pytest -q
.venv/bin/ruff check etl tests-contract
.venv/bin/python -m etl.pipeline --region sao-paulo --out data/processed/instance.json
.venv/bin/python -m etl.oracle --instance data/processed/instance.small.json   # MIP gap

# Frontend (when web/ lands)
npm --prefix web install && npm --prefix web run dev     # http://localhost:5173
npm --prefix web run lint && npm --prefix web run build
```

If a command above does not exist yet, implement it rather than changing the
documented interface; update this file only if the interface genuinely changes.

## Layout

```
solver/
  Cargo.toml              workspace root
  solver-core/            pure lib: model types, evaluators, solvers
    src/{model,eval,solvers}/...
  solver-api/             axum server + CLI binary over solver-core
etl/
  pipeline.py             download/process → instance artefact (CLI)
  sources/{ssp_sp,dadoscrimesp,synthetic}.py
  oracle.py               scipy.optimize.milp baseline on small instances
  tests/
web/                      Vite + React + TS app
  src/{components,pages,api}/...
data/
  raw/                    downloaded source files (gitignored, never committed)
  processed/              instance.* artefacts, cached OD matrices (gitignored)
schemas/                  instance/solution JSON schemas (versioned)
tests-contract/           cross-language schema round-trip tests
```

## Conventions

- **Naming**: follow the established language convention — Rust uses
  `snake_case` fns/vars and `PascalCase` types; Python `snake_case` /
  `PascalCase`; TS uses `camelCase`/`PascalCase`. Short, descriptive names.
  `SCREAMING_SNAKE_CASE` for constants everywhere.
- **Purity**: `solver-core` is pure over `&Problem` — no I/O, no globals.
  All randomness flows through an explicitly seeded RNG passed by the caller;
  results must be reproducible given `(instance, seed, iteration budget)`.
- **Contract**: `schemas/` JSON schemas are the single source of truth for
  the instance/solution format (`"schema": N` field required). Changing them
  bumps the version and updates the contract tests — never drift silently.
- **Types**: `Problem`, `Solution`, `Scenario` are non-trivial types with
  enforced invariants (a `Solution` carries exactly `p` distinct eligible
  site indices — checked on construction in Rust, validated at the API edge).
- **Failures**: degrade loudly. If a data source is unavailable, log a clear
  warning stating what was lost and fall back to the synthetic generator —
  never silently substitute data. API errors are structured `{error:{code,
  message}}`; never swallow exceptions.
- **Comments**: only contracts, invariants, non-obvious math (e.g. the delta
  evaluation for swaps), or difficult details. No narrated progress comments.
- **Dependencies**: verify a crate/library is already in `Cargo.toml` /
  `pyproject.toml` before importing. Prefer stdlib/first-party solutions.

## Data rules

- Raw SSP-SP exports and any row-level BO data live in `data/raw/` and are
  **gitignored** — incident-level records must not be committed. Only
  aggregate/derived artefacts may be committed, and only if small and
  non-sensitive.
- Data sources, licences, and known pitfalls (e.g. double-counting categories
  in SSP data) are documented in `ARCHITECTURE.md` §3 — keep it current.
- ETL and tests must run fully offline via the synthetic generator.

## Workflow

1. Check `git status` first; never overwrite uncommitted user changes.
2. Non-trivial work: agree the design against `ARCHITECTURE.md` first;
   update the doc if the design changes.
3. Bug fixes: write a failing test first, then fix, then confirm green.
4. Solver changes must re-run the MIP-gap benchmark; record the gap.
5. Commit in atomic units with clear messages; never commit broken states.

## Verification checklist (before "done")

- [ ] `cargo test`, `cargo clippy -D warnings`, `cargo fmt --check` green.
- [ ] `pytest`, `ruff check` green for ETL changes.
- [ ] Solver invariants tested: `|sites| = p`, all sites eligible, coverage
      matches brute-force recomputation on a small instance.
- [ ] Contract tests pass if `schemas/` touched.
- [ ] Reproducibility: same seed → same solution.
- [ ] Gap vs MIP oracle recorded for heuristic changes.

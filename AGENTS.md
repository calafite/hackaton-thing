# AGENTS.md

Instructions for agents and contributors working on this repository.

## Project

**PatrolOpt** (working name): an optimisation solver that recommends where to
position scarce security resources (patrol cars, foot officers, mobile posts)
using historical crime statistics — primarily SSP-SP *boletins de ocorrência*
data — subject to operational constraints (e.g. sites where units may not
stand/park), with an explicit equity objective: correcting the current
imbalance in which some districts are over-policed while others lack coverage.

Read `ARCHITECTURE.md` before making non-trivial changes — it contains the
formal model, module boundaries, and the rationale behind design decisions.

## Stack

- Python >= 3.11, package `patrolopt` under `src/`.
- Core deps: `numpy`, `pandas`, `scipy` (exact MIP baseline via `scipy.optimize.milp`/HiGHS).
- Geo deps (data layer): `geopandas`, `shapely`.
- Demo deps (optional, extra `demo`): `streamlit`, `folium`.
- Dev deps (extra `dev`): `pytest`, `ruff`.
- Do not add heavyweight dependencies (e.g. OSMnx, numba, Gurobi) without
  recording the justification in `ARCHITECTURE.md` — see *Design decisions*.

## Commands

```bash
# Setup (uv preferred; plain pip works too)
uv sync --extra dev --extra demo
# or: python -m venv .venv && .venv/bin/pip install -e ".[dev,demo]"

# Tests / quality gates — run all three before committing
uv run pytest -q
uv run ruff check src tests
uv run ruff format --check src tests

# Pipeline: download/process data -> build problem -> solve -> write results
uv run python -m patrolopt.pipeline --region sao-paulo --resources 40 --radius-m 1500

# Exact MIP baseline on a downsampled instance (optimality-gap check)
uv run python -m patrolopt.baseline --downsample 0.05

# Demo
uv run streamlit run demo/app.py
```

If a command above does not exist yet, implement it rather than changing the
documented interface; update this file only if the interface genuinely changes.

## Layout

```
data/raw/            downloaded source files (gitignored, never committed)
data/processed/      cleaned parquet/GeoJSON intermediates (gitignored)
src/patrolopt/
  data/              source loaders + synthetic fallback generator
  model/             Problem/Solution types, constraints, objectives
  solvers/           constructive, local search, ILS, ruin & recreate, SA, exact
  eval/              metrics (coverage %, per-district coverage, Gini, gap vs MIP)
  pipeline.py        end-to-end CLI entry point
demo/                streamlit app + folium map output (no solver logic)
tests/               pytest suite, mirrors src layout
```

## Conventions

- **Naming**: follow the established language convention — Python uses
  `snake_case` for variables/functions, `PascalCase` for classes/types,
  `SCREAMING_SNAKE_CASE` for module constants. Short, descriptive names.
- **Purity**: solvers are pure functions over a `Problem` — no I/O, no globals,
  no hidden state. All randomness flows through an explicit `numpy.random.Generator`
  seeded by the caller; results must be reproducible given a seed.
- **Types**: `Problem`, `Solution`, `Scenario` are frozen dataclasses; annotate
  all public APIs. Make infeasible states unrepresentable (e.g. a `Solution`
  carries exactly `p` distinct site indices).
- **Determinism**: the same `(Problem, seed, budget)` must yield the same
  `Solution`. Wall-clock budgets are allowed to be approximate but must not
  break reproducibility of tests (tests use iteration budgets).
- **Failures**: degrade loudly. If a data source is unavailable, log a clear
  warning stating what was lost and fall back to the synthetic generator —
  never silently substitute data. Never swallow exceptions.
- **Comments**: only contracts, invariants, non-obvious math (e.g. the delta
  evaluation for swaps), or difficult details. No narrated progress comments.
- **Dependencies**: verify a library is already in `pyproject.toml` before
  importing it. Prefer stdlib/numpy/pandas solutions.

## Data rules

- Raw SSP-SP exports and any row-level BO data live in `data/raw/` and are
  **gitignored** — they contain incident-level records that must not be
  committed. Only aggregate/derived artefacts may be committed, and only if
  small and non-sensitive.
- Data sources, licences, and known pitfalls (e.g. double-counting categories
  in SSP data) are documented in `ARCHITECTURE.md` — keep that section current.
- The pipeline must run end-to-end offline using `data/synthetic.py`; tests
  must not hit the network.

## Workflow

1. Check `git status` first; never overwrite uncommitted user changes.
2. Non-trivial work: agree the design against `ARCHITECTURE.md` first;
   update the doc if the design changes.
3. Bug fixes: write a failing test first, then fix, then confirm green.
4. Solvers must be validated against the MIP baseline on small instances
   (record the optimality gap in the test or benchmark output).
5. Commit in atomic units with clear messages; never commit broken states.

## Verification checklist (before "done")

- [ ] `pytest -q` green, `ruff` clean.
- [ ] Solver invariants tested: `|sites| = p`, all sites eligible, coverage
      metric matches a brute-force recomputation on a small instance.
- [ ] Reproducibility: same seed → same solution.
- [ ] Gap vs MIP baseline recorded for heuristic changes.

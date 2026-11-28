# YAMA

**YAMA** is a decision-support system that tells a police command *where to
station its patrol vehicles* so that the areas with the most crime risk are
reached fastest. It reads historical crime data, builds a risk map of the
city, and computes the best base position for every available vehicle — while
respecting where each type of vehicle is allowed to go.

It is a **prevention** tool: it positions vehicles before incidents happen. It
does not dispatch cars to live calls and it does not predict individual crimes.

> Status: hackathon prototype. Results are model estimates on public data, not
> operational recommendations. See [Limitations](#limitations).

---

## 1. What the project is

A three-tier application:

| Tier | Folder | What it does |
|---|---|---|
| **Solver** (Rust) | `solver/` | The optimisation engine and its HTTP API / CLI. All placement logic lives here. |
| **Data pipeline** (Python) | `etl/` | Turns raw crime reports and map data into an *instance*: a JSON file describing areas, demand, candidate base points and travel times. |
| **Web app** (React) | `web/` | Lets a user pick a dataset, set how many vehicles of each type exist, run the solver and read the result on a map in plain language. |

The three tiers talk through versioned JSON contracts in `schemas/`. The formal
model and doctrine rules are specified in `ARCHITECTURE.md` and `specs/`.

**What the solver decides**

- **Where each vehicle goes.** Each standard patrol car, motorcycle and
  tactical team is assigned to a base point.
- **How much each added vehicle helps.** A fleet-sizing curve shows coverage
  for every fleet size, where returns start to diminish, and the smallest
  fleet that meets the service targets.
- **How to react when vehicles get busy.** `/rebalance` proposes a small
  number of relocations to cover the gap left by units tied up on incidents.

**Rules it always respects**

- Forbidden zones: a vehicle type is never placed where it is not allowed
  (for example, only tactical teams enter high armed-risk areas, and only in
  pairs; other vehicles cover those areas from the perimeter).
- Per-type fleet limits: it never uses more vehicles of a type than exist.
- Per-site and per-district capacity limits.
- District fairness: every district has a minimum coverage target, so the
  plan cannot simply pile every vehicle onto the city centre.

## 2. Impact

The problem YAMA addresses is the mismatch between where crime happens and
where policing effort goes.

- **The mismatch is measurable.** Using Rio de Janeiro's open ISP data
  (`etl/isp_map.py`, map in `maps/isp-crime-police.html`), the rank correlation
  between recorded crime and recorded police activity is about 0.65 across the
  state and only about 0.44 inside the capital. Note that "activity" there
  means recorded enforcement output, not deployed vehicles.
- **Positioning changes outcomes in the model.** On the São Paulo instance
  (8,896 areas, 800 candidate base points, 284,941 deduplicated incident
  reports), placing an assumed fleet of 120 vehicles gives 87.1% modeled risk
  coverage at a 2.8-minute modeled mean response, and meets every district
  minimum from 112 vehicles up. With 30 vehicles the same model covers 44%.
- **It makes trade-offs visible.** A commander can see what one more vehicle
  buys, which districts are left under their minimum, and what happens when
  units become unavailable.

These numbers are outputs of the model on assumed fleet sizes and estimated
travel times. They show what the tool computes; they are not measured
real-world effects.

## 3. How it innovates

- **Two classic location models combined.** Maximal covering (cover as much
  demand as possible) plus a p-median term (keep demand-weighted response time
  low), instead of either alone.
- **Coverage that fades with travel time.** A vehicle does not cover a fixed
  radius. Its effect on an area decays smoothly with travel time, and several
  vehicles reaching the same area add up with diminishing returns.
- **Policing doctrine as hard constraints.** Zone access tiers, perimeter
  containment of high-risk enclaves, mandatory tactical pairing and site
  capacity are enforced by the solver, not left to the operator.
- **Mixed fleets with real limits.** Each vehicle type has its own speed,
  reach, access rules and available count.
- **Fairness built in.** District minimums and a worst-district term keep the
  plan from optimising the average at the expense of the periphery.
- **Uses the whole fleet.** Every available vehicle is placed while it still
  adds coverage; the diminishing-returns point is reported as information.
- **Time of day.** Optional time windows change demand, zone tiers and travel
  times per shift.
- **Fast enough to be interactive.** The full São Paulo instance solves in
  about one second; small instances in about 0.1 seconds. The same seed always
  gives the same answer.
- **Explains itself.** The web app describes every number in plain language
  and states what each number does *not* mean.

## 4. How it would be applied in real life

1. **Before a shift**, the planning cell loads the city dataset, enters how
   many vehicles of each type are available tonight, picks a profile
   (steady, balanced, faster response) and runs the plan.
2. **The output** is a list of vehicle-to-base-point assignments, a coverage
   map, district-by-district coverage against targets, and the fleet-sizing
   curve.
3. **During the shift**, when units are tied up, `/rebalance` suggests at most
   a few short relocations, only when the gain outweighs the cost of moving.
4. **For budgeting**, the sizing curve answers "how many vehicles do we need
   to meet our targets?" and "what does each extra vehicle buy?".

What a real deployment would still need:

- The agency's own data: actual roster, real base points, road travel times
  with traffic, and current restricted-area intelligence.
- Validation of the coverage model against historical response times.
- Review by the people accountable for deployment decisions. YAMA supports a
  decision; it should not make it.
- Attention to feedback loops: recorded crime reflects where police already
  look, so the demand map should be audited for bias.

## 5. Tools, models and APIs used

**Languages and frameworks**

| Area | Tools |
|---|---|
| Solver | Rust (edition 2024), `serde` / `serde_json`, `rand` + `rand_chacha` (seeded randomness), `thiserror`, `axum` + `tokio` (HTTP), `clap` (CLI), `tracing` (logs) |
| Data pipeline | Python 3.11+, `pandas`, `geopandas`, `h3`, `scipy`, `pyarrow`, `python-calamine`, `openpyxl`, `requests`, `jsonschema`; optional `osmnx`; `pytest`, `ruff` |
| Web | React 18, TypeScript, Vite 6, MapLibre GL JS, `h3-js` |

**Mathematical models**

- Maximal Covering Location Problem (Church & ReVelle, 1974) with
  probabilistic, saturating coverage.
- p-median (demand-weighted response time).
- Logistic decay of coverage with travel time, per vehicle type.
- Equity terms: per-district coverage floors and a worst-district (maximin)
  term.
- Search: greedy construction, Teitz–Bart swap local search, and seeded
  iterated local search; greedy best-improvement for rebalancing.
- Demand: severity-weighted crime counts on H3 hexagons, log-compressed and
  scaled by population density and circulation.

**AI models.** The application itself uses no machine-learning or language
model. The in-app assistant is rule-based. AI coding agents were used to help
write the code.

**Data sources and external services**

| Source | Used for |
|---|---|
| SSP-SP *boletins de ocorrência* export (`SPDadosCriminais_2026.xlsx`) | Geocoded crime reports for São Paulo |
| dadoscrimesp (delegacia areas + Censo 2022 population) | District polygons and population |
| ISP-RJ open data (`ispdados.rj.gov.br`) | Rio crime-vs-police-activity analysis |
| GeoSampa / IBGE Censo 2022 | Context layers for the hexagon dataset (`etl/hex_dataset.py`) |
| OpenStreetMap via `osmnx` (optional) | Street-snapped base points, road travel times |
| OpenFreeMap vector tiles | Basemap in the web app (no API key) |
| Uber H3 | Hexagonal grid for areas |

**Solver HTTP API** (served by `solver-api`, also under the `/api` prefix)

| Method | Path | Purpose |
|---|---|---|
| GET | `/healthz` | Liveness check |
| GET | `/instances` | Names of available instance files |
| GET | `/instances/{ref}` | One instance as JSON |
| POST | `/plan` | Place the fleet and return the sizing curve |
| POST | `/rebalance` | Propose relocations for a given fleet state |

Errors are always `{"error": {"code": "...", "message": "..."}}`.

---

## Run everything from zero

### Prerequisites

| Tool | Version | Needed for |
|---|---|---|
| Git | any recent | Cloning |
| Rust toolchain (`rustup`, `cargo`) | 1.85 or newer (edition 2024) | Solver |
| Node.js + npm | Node 20 or newer | Web app |
| Python | 3.11 or newer | Data pipeline and its tests (optional for just running the app) |

Internet access is needed to download packages and, at runtime, for the map
tiles. The instance files needed to run the app are already in the repository
(`data/processed/`), so the data pipeline is optional.

### 1. Clone

```bash
git clone git@github.com:calafite/hackaton-thing.git
cd hackaton-thing
```

### 2. Build and start the solver

```bash
cd solver
cargo build --release -p solver-api
./target/release/solver --port 8080 --instances-dir ../data/processed
```

Leave it running. Check it from another terminal:

```bash
curl http://127.0.0.1:8080/healthz        # {"status":"ok"}
```

### 3. Install and start the web app

```bash
cd web
npm install
npm run dev
```

Open <http://localhost:5173>. The left panel should report that the Rust
planning service is connected. Pick a sample dataset, adjust the vehicles
available per type, and create a plan.

If the solver is not reachable, the web app falls back to a small in-browser
demo solver and labels its results as a demo.

### 4. (Optional) Rebuild the data

```bash
python3 -m venv .venv
.venv/bin/pip install -e ".[dev]"          # add ",osm" inside the brackets for OSM routing
.venv/bin/python -m etl.pipeline --shift all --routing haversine \
    --out data/processed/instance.json --small-out data/processed/instance.small.json
.venv/bin/python -m etl.pipeline --shift night --routing haversine \
    --out data/processed/instance.night.json --small-out data/processed/instance.night.small.json
```

The raw SSP-SP export (`data/raw/SPDadosCriminais_2026.xlsx`, about 134 MB) is
not in the repository because it exceeds GitHub's file-size limit. Download it
from the SSP-SP open-data portal and place it at that path. If the file is
missing, the pipeline says so loudly and builds a synthetic instance instead.

To use the new files as web samples, copy the two `*.small.json` files into
`web/public/examples/`.

### 5. Run the tests

```bash
cd solver && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
.venv/bin/pytest -q && .venv/bin/ruff check etl tests-contract
npm --prefix web run lint && npm --prefix web run build
```

Some solver tests read `data/processed/instance.small.json`; they are skipped
or fail if that file is missing.

---

## Configuration

### Environment variables

| Variable | Tier | Default | Meaning |
|---|---|---|---|
| `VITE_API_BASE` | Web (build/dev time) | `/api` | Base URL of the solver API. With the default, the dev server proxies `/api` to `http://localhost:8080`. For a deployed site set it to the solver's public URL, e.g. `https://solver.example.org`. |
| `RUST_LOG` | Solver | `info` | Log level/filter for the solver (`debug`, `warn`, `solver_api=debug`, ...). |

No API keys or secrets are required.

Example for a production build of the web app:

```bash
VITE_API_BASE=https://solver.example.org npm --prefix web run build   # output in web/dist
```

### Solver options (command-line flags)

| Flag | Default | Meaning |
|---|---|---|
| `--port` | `8080` | Port to listen on |
| `--host` | `127.0.0.1` | Address to bind; use `0.0.0.0` to accept outside connections |
| `--instances-dir` | `../data/processed` | Folder of `<name>.json` instances that requests can reference by name |

If you change the solver port, also change the proxy target in
`web/vite.config.ts` or set `VITE_API_BASE`.

### Planning options (per request)

| Field | Meaning |
|---|---|
| `preset` | `stable_low_move`, `balanced` (default) or `max_response` |
| `p_max` | Largest total fleet to consider |
| `fleet_pool` | Vehicles available per type; overrides the instance's `available_units` |
| `busy_units` | Units already committed; they count against the fleet but give no coverage |
| `sla` | Override the coverage, response-time and elbow targets |
| `time_window` / `hour_of_day` | Select a time-of-day window, if the instance defines them |
| `solver` | `algo` (`greedy`, `swap`, `ils`), `seed`, `budget_ms` |

Fleet sizes used by the data pipeline are set in `etl/config.py`
(`FLEET_COUNTS`, `FLEET_COUNTS_SMALL`). They are placeholder figures; replace
them with the real roster.

---

## Using the solver directly

**HTTP**

```bash
curl -X POST http://127.0.0.1:8080/plan -H 'content-type: application/json' -d '{
  "schema": 1,
  "instance_ref": "instance.small",
  "p_max": 20,
  "preset": "balanced",
  "fleet_pool": {"StandardPatrol": 14, "MotoPatrol": 4, "TacticalUnit": 2}
}'
```

**Command line**

```bash
cd solver
./target/release/solver plan --instance ../data/processed/instance.small.json \
    --p-max 20 --algo ils --budget 200ms --seed 1
./target/release/solver rebalance --instance ../data/processed/instance.small.json \
    --state fleet_state.json --preset balanced      # fleet_state.json is a file you provide
```

`--state` takes a rebalance request, an object with a `units` list, or a bare
list of unit statuses; run `solver rebalance --help` for details.

---

## Codebase guide

```
solver/                     Rust workspace
  solver-core/              Pure library: no I/O, no globals, seeded randomness
    src/model/              Types mirroring the JSON schemas (instance, plan, rebalance, presets)
    src/problem.rs          Validates an instance and indexes it: demand per area,
                            coverage of each area from each base point per vehicle type
    src/eval/               Objective and incremental evaluation of a placement
    src/solvers/            Greedy construction, swap local search, iterated local search
    src/plan.rs             /plan: fleet resolution, sizing curve, recommendation, summary
    src/rebalance.rs        /rebalance: relocations under anti-churn rules
    src/error.rs            Error type with stable machine codes
    tests/                  Contract, doctrine, determinism and brute-force checks
  solver-api/               Binary `solver`
    src/server.rs           HTTP routes, CORS, request limits, bounded blocking solves
    src/store.rs            Loads and caches instance files by name
    src/cli.rs              `serve`, `plan`, `rebalance` subcommands
    src/error.rs            Maps solver errors to HTTP statuses
etl/                        Python data pipeline
  pipeline.py               Command-line entry: raw data -> instance JSON
  build.py                  Assembles microzones, base points, travel times, small variants
  config.py                 Severity weights, vehicle catalog, fleet counts, routing constants
  schema.py                 Validates output against schemas/
  sources/                  Loaders: ssp_sp, dadoscrimesp, osm, geosampa (stub), synthetic
  hex_dataset.py            Crime dataset on the H3 resolution-8 grid of São Paulo
  hex_travel.py             Road travel-time and distance matrices on that grid
  isp_map.py                Builds the Rio crime-vs-police-activity map
  oracle.py                 Exact-solution baseline (not implemented yet)
web/                        React app
  src/App.tsx               Page state: dataset, form, plan
  src/components/           LeftPanel (inputs + results), MapView, CurveChart, ChatPanel
  src/api.ts                Calls to the solver API
  src/localSolver.ts        In-browser demo fallback, used only when the solver is unreachable
  src/schemaCheck.ts        Checks an uploaded dataset before use
  src/displayLabels.ts      User-facing labels and summaries
  src/types.ts              TypeScript mirrors of the JSON contracts
  public/examples/          Sample instances bundled with the site
schemas/                    JSON Schemas: instance, plan and rebalance request/response
specs/                      Detailed model, doctrine, sizing, redeployment and API specs
tests-contract/             Schema tests, including the examples in specs/06
data/raw/                   Source files (large raw exports are not committed)
data/processed/             Built instances and derived datasets
maps/                       Standalone Rio analysis map
ARCHITECTURE.md             Formal model, system overview, design decisions, references
AGENTS.md                   Conventions and commands for contributors and coding agents
```

**How a plan request flows**

1. The web app sends `POST /api/plan` with the dataset (or its name), the
   vehicles available per type and the chosen profile.
2. `solver-api` parses the request, loads the instance, and runs the solve on
   a worker thread.
3. `solver-core` validates the instance, computes demand and coverage, places
   the fleet, and builds the sizing curve.
4. The response carries the assignments, per-district coverage, the curve and
   a plain-language summary. The web app draws it on the map.

**Instance format in brief** (`schemas/instance.v1.schema.json`)

| Section | Content |
|---|---|
| `unit_catalog` | Vehicle types: reach, speed class, allowed zones, pairing rule, `available_units` |
| `regions` | Districts with their minimum coverage and capacity |
| `microzones` | H3 areas with weighted crime, population, circulation and zone tier |
| `base_points` | Candidate positions with allowed vehicle types and capacity |
| `travel_pb_to_cell`, `travel_pb_to_pb` | Travel minutes by car and motorcycle |
| `time_windows` (optional) | Shifts with their own demand and travel multipliers |

---

## Limitations

- **Travel times are estimates.** The shipped instances use straight-line
  distance with a detour factor and a fixed speed, not road routes or traffic.
- **Fleet sizes are assumed.** The per-type counts in the instances are
  placeholder figures.
- **Base points are a regular grid**, not real stations or street-snapped
  positions (the optional OSM path does that but is not what was shipped).
- **Vulnerability data is missing.** The social-vulnerability layer is not
  wired in, so that factor contributes nothing to demand.
- **Circulation is a proxy** derived from the kinds of places where incidents
  were recorded.
- **Night data is partial.** Only about 20% of reports carry a time period.
- **Optimality is not benchmarked.** The solver matches exhaustive search on
  tiny instances, but the exact-solution baseline (`etl/oracle.py`) is not
  implemented, so there is no measured gap on real instances.
- **Time windows are tested on hand-built instances only.** No shipped
  dataset defines them yet.
- **Map lines are not routes.** They link a vehicle to the areas it serves.
- **Recorded crime is not actual crime.** Reporting rates and existing police
  presence shape the data.

## Troubleshooting

| Symptom | Fix |
|---|---|
| Web app shows demo mode | Start the solver on port 8080, then restart `npm run dev`. |
| `instance_not_found` | The name must match a file in `--instances-dir`, without path separators. |
| Port already in use | Pass another `--port` to the solver, or `npm run dev -- --port 5174`. |
| Blank map | The basemap needs internet access to `tiles.openfreemap.org`. |
| `cargo` rejects edition 2024 | Update Rust: `rustup update stable`. |

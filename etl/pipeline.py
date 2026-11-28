"""ETL entry point: SSP-SP / dadoscrimesp sources -> instance artefact.

Produces the versioned instance JSON consumed by solver-api/CLI, per
schemas/instance.v1.schema.json. Falls back to etl.sources.synthetic
(loudly) when real data is unavailable.

Usage:
    python -m etl.pipeline --input data/raw/SPDadosCriminais_2026.xlsx \
        --shift all --routing haversine \
        --out data/processed/instance.json \
        --small-out data/processed/instance.small.json
"""

from __future__ import annotations

import argparse
import json
import logging
from pathlib import Path

import geopandas as gpd

from etl import build, config, schema
from etl.sources import dadoscrimesp, geosampa, osm, ssp_sp, synthetic

log = logging.getLogger("etl.pipeline")


def _region_union(regions: gpd.GeoDataFrame | None):
    if regions is not None and not regions.empty:
        return regions.union_all()
    b = config.SP_BBOX
    from shapely.geometry import box

    return box(b["lon_min"], b["lat_min"], b["lon_max"], b["lat_max"])


def run(args: argparse.Namespace) -> tuple[dict, dict | None]:
    notes: list[str] = []

    incidents = None
    if args.input and Path(args.input).exists():
        incidents = ssp_sp.load_incidents(Path(args.input))
    else:
        log.warning(
            "INPUT FILE UNAVAILABLE (%s) — building SYNTHETIC fallback instance; "
            "demand surface is fake, suitable for plumbing tests only",
            args.input,
        )
        instance = synthetic.generate(seed=args.seed)
        schema.validate(instance)
        return instance, None

    if args.shift != "all":
        periods = config.SHIFT_PERIODS[args.shift]
        before = len(incidents)
        incidents = incidents[incidents["periodo"].isin(periods)]
        share = 100.0 * len(incidents) / max(before, 1)
        notes.append(
            f"shift={args.shift}: {len(incidents)} of {before} incidents kept "
            f"({share:.0f}%; DESC_PERIODO missing on the rest of the export)"
        )
        log.info(notes[-1])

    regions = dadoscrimesp.load_regions()
    if regions is None:
        notes.append(
            "dadoscrimesp unavailable — regions derived from BO delegacia names; "
            "pop_density_norm = 0"
        )
    geosampa.load_vulnerability()  # logs degraded component
    notes.append("vulnerability_norm = 0.0 (GeoSampa/IPVS layer not wired)")
    notes.append("circulation_poi_norm is an in-data proxy (incident tipolocal categories)")

    cells = build.build_microzones(incidents, regions)

    pbs, graph = (None, None)
    routing = args.routing
    if routing == "osm":
        pbs, graph = osm.osm_base_points(_region_union(regions), args.n_pbs)
        if pbs is None:
            routing = "haversine_circuity"
            notes.append("OSM unavailable — grid base points + haversine*circuity travel times")
    if pbs is None:
        pbs = osm.grid_base_points(_region_union(regions), args.n_pbs, args.seed)
        if routing == "osm":
            routing = "haversine_circuity"
        notes.append("approximate_base_points (seeded grid, not street-snapped)")
    pbs = build.build_base_points(pbs, cells, regions)

    if graph is not None:
        pb_to_cell, pb_to_pb = osm.travel_times_osm(graph, pbs, cells)
    else:
        pb_to_cell, pb_to_pb = osm.travel_times_haversine(pbs, cells)
    pb_to_cell = build.add_perimeter_factors(pb_to_cell, pbs, cells)

    log.info("provenance: shift=%s routing=%s n_incidents=%d", args.shift, routing, len(incidents))
    for note in notes:
        log.warning("instance note: %s", note)
    meta = build.base_metadata(f"sao-paulo-{args.shift}-shift-v1")
    instance = build.assemble(cells, pbs, pb_to_cell, pb_to_pb, regions, meta)
    schema.validate(instance)
    return instance, build.downsample(instance)


def main() -> int:
    ap = argparse.ArgumentParser(prog="etl.pipeline")
    ap.add_argument("--input", default="data/raw/SPDadosCriminais_2026.xlsx")
    ap.add_argument("--out", default="data/processed/instance.json")
    ap.add_argument("--small-out", default="data/processed/instance.small.json")
    ap.add_argument("--shift", choices=["all", "day", "night"], default="all")
    ap.add_argument("--routing", choices=["haversine", "osm"], default="haversine")
    ap.add_argument("--n-pbs", type=int, default=800)
    ap.add_argument("--seed", type=int, default=1)
    args = ap.parse_args()

    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")
    instance, small = run(args)

    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(instance, ensure_ascii=False))
    log.info(
        "wrote %s: %d microzones, %d PBs, %d+%d travel entries",
        out,
        len(instance["microzones"]),
        len(instance["base_points"]),
        len(instance["travel_pb_to_cell"]),
        len(instance["travel_pb_to_pb"]),
    )
    if small is not None:
        sp = Path(args.small_out)
        sp.write_text(json.dumps(small, ensure_ascii=False))
        log.info(
            "wrote %s (%d cells x %d PBs)", sp, len(small["microzones"]), len(small["base_points"])
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

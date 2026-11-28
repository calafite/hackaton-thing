"""Converte o dataset H3 r8 (etl.hex_dataset + etl.hex_travel) em uma instância
schema v1 (schemas/instance.v1.schema.json) para o solver-api e o front.

Uso:
    python -m etl.hex_instance --hex-dir data/processed/hex_r8 \
        --out data/processed/instance.hex_r8.json

Mapeamento:
- microzona = hexágono com via próxima e (ocorrência ou população); demanda =
  peso_severidade, com a quebra por faixa horária em by_time_window;
- região = distrito municipal (GeoSampa);
- ponto-base = centroide de cada hexágono com pode_posicionar e via próxima;
- tempos = matriz OSM (velocidade máxima da via, sem trânsito) x --time-factor.
HighArmedRisk segue o critério de etl.build/etl.sources.osm: centroide dentro
de um enclave de etl.config ou parcela de BOs em favela/local clandestino
(n_favela); `perigosa` é concentração de crime e não entra nisso.
circulation_poi_norm e vulnerability_norm ficam em 0 (sem fonte no dataset).
"""

from __future__ import annotations

import argparse
import json
import logging
import re
import unicodedata
from pathlib import Path

import geopandas as gpd
import numpy as np
import pandas as pd

from etl import build, config, schema
from etl.sources import osm

log = logging.getLogger(__name__)

TIME_BANDS = {"madrugada": (0, 6), "manha": (6, 12), "tarde": (12, 18), "noite": (18, 24)}
FLEET_MIX = {"StandardPatrol": 0.7, "MotoPatrol": 0.2, "TacticalUnit": 0.1}
NO_REGION = "Sem distrito"


def _slug(name: str) -> str:
    ascii_name = unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode()
    return "dist_" + re.sub(r"[^a-z0-9]+", "_", ascii_name.lower()).strip("_")


def _fleet(total: int | None) -> dict[str, int] | None:
    if total is None:
        return None
    counts = {k: int(total * share) for k, share in FLEET_MIX.items()}
    counts["StandardPatrol"] += total - sum(counts.values())
    return counts


def _high_armed_risk(hexes: pd.DataFrame) -> np.ndarray:
    pts = gpd.GeoSeries(gpd.points_from_xy(hexes["lon"], hexes["lat"]), crs="EPSG:4326")
    in_enclave = pts.within(osm._enclave_polys().union_all()).to_numpy()
    favela = (hexes["n_favela"] >= config.FAVELA_MIN_INCIDENTS) & (
        hexes["n_favela"] / hexes["n_ocorrencias"].clip(lower=1) >= config.FAVELA_MIN_SHARE)
    return in_enclave | favela.to_numpy()


def convert(hexes: pd.DataFrame, t: np.ndarray, has_road: np.ndarray, *, time_factor: float,
            pb_max_units: int, fleet_total: int | None) -> dict:
    hexes = hexes.reset_index(drop=True)
    hexes["distrito"] = hexes["distrito"].fillna(NO_REGION)
    hexes["region_id"] = hexes["distrito"].map(_slug)
    hexes["zone_tier"] = np.where(_high_armed_risk(hexes), "HighArmedRisk", "RegularUrban")
    is_cell = has_road & ((hexes["peso_severidade"] > 0) | (hexes["populacao"] > 0)).to_numpy()
    is_pb = has_road & hexes["pode_posicionar"].to_numpy(bool)
    lost = hexes.loc[~is_cell, ["n_ocorrencias", "populacao"]].sum()
    log.warning("células fora da instância (sem via ou sem demanda): %d — %d ocorrências, %.0f hab",
                int((~is_cell).sum()), int(lost["n_ocorrencias"]), lost["populacao"])

    cells = hexes[is_cell].sort_values("peso_severidade", ascending=False)
    cell_rows, pb_rows = cells.index.to_numpy(), np.flatnonzero(is_pb)
    pop_norm = build.winsorized_norm(cells["pop_densidade_km2"])
    # PB doctrine fields (tier, perimeter throat, tactical pairing) as in etl.pipeline.
    pbs = osm._classify_pbs(hexes.iloc[pb_rows].reset_index(drop=True))
    pbs["max_units"] = pbs["max_units"].clip(lower=pb_max_units)
    log.info("HighArmedRisk: %d microzonas, %d pontos-base (%d de perímetro)",
             int((cells["zone_tier"] == "HighArmedRisk").sum()),
             int((pbs["zone_tier"] == "HighArmedRisk").sum()), int(pbs["is_perimeter_access"].sum()))
    microzones = [
        {
            "cell_id": k,
            "h3_index": r.h3,
            "lat": round(float(r.lat), 7),
            "lon": round(float(r.lon), 7),
            "region_id": r.region_id,
            "zone_tier": r.zone_tier,
            "weighted_crimes": round(float(r.peso_severidade), 3),
            "pop_density_norm": round(float(pop_norm.loc[r.Index]), 4),
            "circulation_poi_norm": 0.0,
            "vulnerability_norm": 0.0,
            "by_time_window": {
                b: {"weighted_crimes": round(float(getattr(r, f"peso_{b}")), 3)} for b in TIME_BANDS
            },
        }
        for k, r in enumerate(cells.itertuples())
    ]
    base_points = [
        {
            "pb_id": k,
            "external_id": r.h3,
            "name": f"{r.distrito} · {r.h3}",
            "lat": round(float(r.lat), 7),
            "lon": round(float(r.lon), 7),
            "region_id": r.region_id,
            "zone_tier": r.zone_tier,
            "is_perimeter_access": bool(r.is_perimeter_access),
            "allowed_unit_types": list(r.allowed_unit_types),
            "min_paired_units": int(r.min_paired_units),
            "max_units": int(r.max_units),
        }
        for k, r in enumerate(pbs.itertuples())
    ]
    har_cells = np.flatnonzero((cells["zone_tier"] == "HighArmedRisk").to_numpy())
    perim_pbs = np.flatnonzero(pbs["is_perimeter_access"].to_numpy())

    def minutes(a: np.ndarray) -> tuple[list[float], list[float]]:
        return (np.round(a, 2).tolist(), np.round(a * config.MOTO_TIME_FACTOR, 2).tolist())

    t = t.astype(float) * time_factor
    sub = t[np.ix_(pb_rows, cell_rows)]
    pi, ci = np.nonzero(sub <= config.TRAVEL_CUTOFF_MIN)
    car, moto = minutes(sub[pi, ci])
    gamma = np.where(np.isin(pi, perim_pbs) & np.isin(ci, har_cells), config.GAMMA_PERIMETER, 1.0)
    pb_to_cell = [
        {"pb_id": int(p), "cell_id": int(c), "car_minutes": a, "moto_minutes": m,
         "perimeter_factor": float(g)}
        for p, c, a, m, g in zip(pi, ci, car, moto, gamma, strict=True)
    ]
    pp = t[np.ix_(pb_rows, pb_rows)].copy()
    np.fill_diagonal(pp, np.inf)
    near = np.argsort(pp, axis=1)[:, :config.PB_TO_PB_NEIGHBORS]
    src = np.repeat(np.arange(len(pb_rows)), near.shape[1])
    dst = near.ravel()
    # The solver mirrors a missing reverse edge, but OSM times are asymmetric:
    # emit both directions of every kept pair with their own times.
    keep = np.zeros(pp.shape, dtype=bool)
    keep[src, dst] = pp[src, dst] <= config.PB_TO_PB_CAP_MIN
    keep = (keep | keep.T) & np.isfinite(pp) & np.isfinite(pp.T)
    src, dst = np.nonzero(keep)
    car, moto = minutes(pp[src, dst])
    pb_to_pb = [
        {"from_pb_id": int(a), "to_pb_id": int(b), "car_minutes": c, "moto_minutes": m}
        for a, b, c, m in zip(src, dst, car, moto, strict=True)
    ]

    by_region = hexes.groupby("region_id")
    density = by_region["populacao"].sum() / by_region["area_km2"].sum()
    names = by_region["distrito"].first()
    capacity = pbs.groupby("region_id")["max_units"].sum()
    regions = [
        {
            "region_id": rid,
            "name": str(names[rid]),
            "coverage_floor": config.REGION_COVERAGE_FLOOR,
            "max_response_min": config.REGION_MAX_RESPONSE_MIN,
            "max_units": int(max(capacity.get(rid, 0), 1)),
            "pop_density": round(float(density[rid]), 1),
        }
        for rid in sorted(cells["region_id"].unique())
    ]
    meta = build.base_metadata("sao-paulo-hex-r8-v1")
    meta["data_source"] = "ssp_sp+ibge_censo2022+geosampa+osm"
    meta["default_time_window"] = None
    return {
        "schema": 1,
        "metadata": meta,
        "time_windows": [
            {"id": b, "label": b, "start_hour": h0, "end_hour": h1, "day_type": "all",
             "car_travel_multiplier": 1.0, "moto_travel_multiplier": 1.0}
            for b, (h0, h1) in TIME_BANDS.items()
        ],
        "unit_catalog": config.unit_catalog(_fleet(fleet_total)),
        "regions": regions,
        "microzones": microzones,
        "base_points": base_points,
        "travel_pb_to_cell": pb_to_cell,
        "travel_pb_to_pb": pb_to_pb,
    }


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--hex-dir", type=Path, default=Path("data/processed/hex_r8"))
    ap.add_argument("--out", type=Path, default=Path("data/processed/instance.hex_r8.json"))
    ap.add_argument("--time-factor", type=float, default=1.0,
                    help="multiplica os tempos OSM (sem trânsito); >1 simula congestionamento")
    ap.add_argument("--pb-max-units", type=int, default=1)
    ap.add_argument("--fleet-total", type=int, default=None,
                    help="frota total, repartida 70/20/10; padrão: etl.config.FLEET_COUNTS")
    a = ap.parse_args(argv)
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s")

    hexes = pd.read_parquet(a.hex_dir / "hex_sp_r8_crimes.parquet").drop(columns="geometry")
    z = np.load(a.hex_dir / "travel_osm_r8.npz")
    if list(hexes["h3"]) != list(z["h3"]):
        raise SystemExit("dataset e matriz de viagem não estão na mesma ordem de células")
    inst = convert(hexes, z["T"], z["has_road"], time_factor=a.time_factor,
                   pb_max_units=a.pb_max_units, fleet_total=a.fleet_total)
    schema.validate(inst)
    a.out.parent.mkdir(parents=True, exist_ok=True)
    a.out.write_text(json.dumps(inst, ensure_ascii=False))
    log.info("%s: %d microzonas, %d pontos-base, %d regiões, %d+%d tempos", a.out,
             len(inst["microzones"]), len(inst["base_points"]), len(inst["regions"]),
             len(inst["travel_pb_to_cell"]), len(inst["travel_pb_to_pb"]))


if __name__ == "__main__":
    main()

"""Matrizes viatura-célula sobre a malha H3 r8: tempo T (min) e distância D (km)
por caminho mínimo na malha viária do OSM (osmnx, rede "drive", velocidades
máximas imputadas pelo osmnx — sem trânsito).

Uso:
    python -m etl.hex_travel --grid data/raw/malha_hex_sp_h3r8.geojson --out data/processed/hex_r8

Saída: travel_osm_r8.npz com T[i, j], D[i, j] (float32, inf = além do corte ou
sem via), has_road[i] e h3[i] — a ordem das linhas é a ordem da malha. D é o
caminho mais curto em distância (base do custo de combustível), T o mais rápido.
"""

from __future__ import annotations

import argparse
import logging
from pathlib import Path

import geopandas as gpd
import h3
import numpy as np
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import dijkstra
from scipy.spatial import cKDTree

log = logging.getLogger(__name__)

CRS_M = "EPSG:31983"
T_CUTOFF_MIN = 45.0
D_CUTOFF_KM = 40.0
INTRA_CELL_MIN = 0.5
MAX_SNAP_M = 1500.0
BUFFER_M = 2000.0
BATCH = 64
DRIVE_HW = ("motorway", "trunk", "primary", "secondary", "tertiary", "unclassified",
            "residential", "living_street", "road", "motorway_link", "trunk_link",
            "primary_link", "secondary_link", "tertiary_link")


def _graph_from_pbf(pbf: Path, poly, work: Path):
    """Recorte local de um extrato .osm.pbf (Geofabrik) com osmium-tool; mesmas
    classes de via que o filtro "drive" do osmnx (sem service/track/path)."""
    import subprocess

    import osmnx as ox

    work.mkdir(parents=True, exist_ok=True)
    box, roads = work / "sp_bbox.osm.pbf", work / "sp_drive.osm"
    w, s, e, n = poly.bounds
    subprocess.run(["osmium", "extract", "-O", "-s", "complete_ways", "-b",
                    f"{w},{s},{e},{n}", str(pbf), "-o", str(box)], check=True)
    subprocess.run(["osmium", "tags-filter", "-O", str(box),
                    *[f"w/highway={h}" for h in DRIVE_HW], "-o", str(roads)], check=True)
    g = ox.graph_from_xml(roads, simplify=True, retain_all=False)
    return ox.truncate.truncate_graph_polygon(g, poly)


def load_graph(grid: gpd.GeoDataFrame, cache: Path, pbf: Path | None = None):
    import osmnx as ox

    if cache.exists():
        return ox.load_graphml(cache)
    poly = grid.to_crs(CRS_M).geometry.union_all().buffer(BUFFER_M)
    poly = gpd.GeoSeries([poly], crs=CRS_M).to_crs("EPSG:4326").iloc[0]
    if pbf is not None:
        log.info("malha viária OSM a partir de %s", pbf)
        g = _graph_from_pbf(pbf, poly, cache.parent)
    else:
        log.info("baixando malha viária OSM (drive) via Overpass…")
        g = ox.graph_from_polygon(poly, network_type="drive", simplify=True)
    g = ox.add_edge_travel_times(ox.add_edge_speeds(g))
    cache.parent.mkdir(parents=True, exist_ok=True)
    ox.save_graphml(g, cache)
    return g


def matrices(grid: gpd.GeoDataFrame, g) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    import osmnx as ox

    nodes, edges = ox.graph_to_gdfs(g)
    nodes = nodes.to_crs(CRS_M)
    nid = {n: k for k, n in enumerate(nodes.index)}
    e = edges.reset_index()[["u", "v", "travel_time", "length"]]
    e = e.groupby(["u", "v"], as_index=False).min()
    u, v, n_nodes = e["u"].map(nid).to_numpy(), e["v"].map(nid).to_numpy(), len(nid)
    a_t = csr_matrix((e["travel_time"].to_numpy(float), (u, v)), shape=(n_nodes, n_nodes))
    a_d = csr_matrix((e["length"].to_numpy(float), (u, v)), shape=(n_nodes, n_nodes))

    cent = gpd.GeoSeries(gpd.points_from_xy(grid.lon, grid.lat), crs="EPSG:4326").to_crs(CRS_M)
    dist, src = cKDTree(np.c_[nodes.geometry.x, nodes.geometry.y]).query(np.c_[cent.x, cent.y])
    has_road = dist <= MAX_SNAP_M

    n = len(grid)
    t = np.full((n, n), np.inf, dtype=np.float32)
    d = np.full((n, n), np.inf, dtype=np.float32)
    for s in range(0, n, BATCH):
        idx = src[s:s + BATCH]
        t[s:s + BATCH] = dijkstra(a_t, indices=idx, limit=T_CUTOFF_MIN * 60)[:, src] / 60.0
        d[s:s + BATCH] = dijkstra(a_d, indices=idx, limit=D_CUTOFF_KM * 1000)[:, src] / 1000.0
        log.info("dijkstra %d/%d", min(s + BATCH, n), n)
    for m in (t, d):
        m[:, ~has_road] = np.inf
        m[~has_road, :] = np.inf
    np.fill_diagonal(t, INTRA_CELL_MIN)
    np.fill_diagonal(d, 0.0)
    return t, d, has_road


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--grid", type=Path, default=Path("data/raw/malha_hex_sp_h3r8.geojson"))
    ap.add_argument("--out", type=Path, default=Path("data/processed/hex_r8"))
    ap.add_argument("--graph-cache", type=Path, default=Path("data/raw/osm_drive_sp.graphml"))
    ap.add_argument("--pbf", type=Path, default=None,
                    help="extrato .osm.pbf local (ex.: Geofabrik sudeste) em vez do Overpass")
    a = ap.parse_args(argv)
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s")

    grid = gpd.read_file(a.grid)
    ll = [h3.cell_to_latlng(c) for c in grid["h3"]]
    grid["lat"], grid["lon"] = [p[0] for p in ll], [p[1] for p in ll]

    t, d, has_road = matrices(grid, load_graph(grid, a.graph_cache, a.pbf))
    a.out.mkdir(parents=True, exist_ok=True)
    np.savez_compressed(a.out / "travel_osm_r8.npz", T=t, D=d, has_road=has_road,
                        h3=grid["h3"].to_numpy(str))
    fin = np.isfinite(t)
    log.info("células sem via: %d | pares alcançáveis (<=%.0f min): %.1f%% | <=20 min: %.1f%%",
             int((~has_road).sum()), T_CUTOFF_MIN, 100 * fin.mean(), 100 * (t <= 20).mean())


if __name__ == "__main__":
    main()

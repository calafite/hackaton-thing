"""Base Point extraction and road travel times from OpenStreetMap (osmnx),
with a documented degraded fallback.

Two modes:
- ``osm``: downloads the drive network for the instance bounding box via
  osmnx, places PBs at navigable nodes (preferring arterial intersections),
  and computes directional travel times with single-source Dijkstra over
  per-edge ``travel_time`` (seconds). RestrictedRoad tiers come from real
  OSM highway classes.
- ``fallback``: seeded jittered grid of candidate points over the region
  polygon and haversine*circuity travel times — flagged
  ``approximate_base_points``/``haversine_circuity`` in the instance
  metadata. Used when osmnx is missing, the download fails, or
  ``--routing haversine`` is passed.
"""

from __future__ import annotations

import logging

import geopandas as gpd
import numpy as np
import pandas as pd
from shapely.geometry import box

from etl import config

log = logging.getLogger(__name__)

_RESTRICTED_HIGHWAYS = {"living_street", "alley", "pedestrian", "steps", "path", "track"}
_ARTERIAL_HIGHWAYS = {
    "primary",
    "secondary",
    "tertiary",
    "primary_link",
    "secondary_link",
    "trunk",
    "trunk_link",
}


def _haversine_km(lat1, lon1, lat2, lon2) -> np.ndarray:
    r = 6371.0
    p1, p2 = np.radians(lat1), np.radians(lat2)
    dp, dl = p2 - p1, np.radians(lon2 - lon1)
    a = np.sin(dp / 2) ** 2 + np.cos(p1) * np.cos(p2) * np.sin(dl / 2) ** 2
    return 2 * r * np.arcsin(np.sqrt(a))


def _enclave_polys() -> gpd.GeoSeries:
    return gpd.GeoSeries(
        [box(e["lon"][0], e["lat"][0], e["lon"][1], e["lat"][1]) for e in config.ENCLAVE_BOXES],
        crs="EPSG:4326",
    )


def _classify_pbs(pbs: pd.DataFrame) -> pd.DataFrame:
    """zone_tier / is_perimeter_access / allowed_unit_types / min_paired / max_units."""
    enclaves = _enclave_polys()
    pts = gpd.GeoSeries(gpd.points_from_xy(pbs["lon"], pbs["lat"]), crs="EPSG:4326")

    inside = pd.Series(False, index=pbs.index)
    near = pd.Series(False, index=pbs.index)
    pts_m = pts.to_crs("EPSG:3857")
    for poly_4326, poly_m in zip(enclaves, enclaves.to_crs("EPSG:3857"), strict=True):
        inside = inside | pts.within(poly_4326)
        # Throat = within ENCLAVE_PERIMETER_M of the enclave boundary on
        # either side; deep interior stays interior (tactical-only).
        near = near | (pts_m.distance(poly_m.boundary) <= config.ENCLAVE_PERIMETER_M)

    pbs = pbs.copy()
    pbs["zone_tier"] = np.where(inside, "HighArmedRisk", "RegularUrban")
    # Perimeter throat: within ENCLAVE_PERIMETER_M of the enclave polygon on
    # either side of the boundary (spec 03.3); interior = inside minus throats.
    pbs["is_perimeter_access"] = near
    interior = inside & ~near
    all_types = ["StandardPatrol", "MotoPatrol", "TacticalUnit"]
    pbs["allowed_unit_types"] = [
        ["TacticalUnit"] if interior.iloc[k] else all_types for k in range(len(pbs))
    ]
    pbs["min_paired_units"] = np.where(interior, 2, 1)
    # Interior HAR PBs must physically host the mandatory tactical pair.
    pbs["max_units"] = np.where(near | interior, 2, 1)
    return pbs


def grid_base_points(region_union, n_target: int, seed: int) -> pd.DataFrame:
    """Fallback PBs: seeded jittered grid clipped to the region polygon."""
    rng = np.random.default_rng(seed)
    minx, miny, maxx, maxy = region_union.bounds
    step_deg = config.PB_SPACING_KM / 111.32
    xs = np.arange(minx, maxx, step_deg)
    ys = np.arange(miny, maxy, step_deg)
    gx, gy = np.meshgrid(xs, ys)
    cand = gpd.GeoSeries(
        gpd.points_from_xy(
            gx.ravel() + rng.uniform(-0.3, 0.3, gx.size) * step_deg,
            gy.ravel() + rng.uniform(-0.3, 0.3, gy.size) * step_deg,
        ),
        crs="EPSG:4326",
    )
    cand = cand[cand.within(region_union)]
    if len(cand) > n_target:
        cand = cand.sample(n_target, random_state=seed).sort_index()
    pbs = pd.DataFrame({"lat": cand.y.values, "lon": cand.x.values})
    pbs["external_id"] = [f"grid_{i}" for i in range(len(pbs))]
    pbs["name"] = None
    return _classify_pbs(pbs).reset_index(drop=True)


def osm_base_points(region_union, n_target: int):
    """Real PBs from OSM street nodes -> (pbs, graph); (None, None) on any
    failure so the caller can fall back loudly."""
    try:
        import osmnx as ox
    except ImportError:
        log.warning("osmnx not installed — OSM base points unavailable")
        return None, None
    try:
        minx, miny, maxx, maxy = region_union.bounds
        g = ox.graph_from_bbox((miny, maxy, minx, maxx), network_type="drive")
    except Exception as exc:  # noqa: BLE001 — Overpass/osmnx failure modes are
        # heterogeneous (HTTP, rate-limit, malformed graph); any failure must
        # degrade loudly to the grid fallback rather than abort the pipeline.
        log.warning("OSM graph download failed (%s) — falling back to grid PBs", exc)
        return None, None

    nodes = ox.convert.graph_to_gdfs(g, edges=False)
    edges = ox.convert.graph_to_gdfs(g, nodes=False)
    arterial_nodes = set()
    for _, e in edges.iterrows():
        hw = e.get("highway")
        hw = {hw} if isinstance(hw, str) else set(hw or [])
        if hw & _ARTERIAL_HIGHWAYS:
            arterial_nodes.update([e.name[0], e.name[1]] if isinstance(e.name, tuple) else [])

    nodes = nodes[nodes.index.isin(arterial_nodes | set(nodes[nodes["street_count"] >= 3].index))]
    nodes = nodes[nodes.geometry.within(region_union)]
    if len(nodes) > n_target:
        nodes = nodes.sample(n_target, random_state=1)
    pbs = pd.DataFrame(
        {
            "external_id": [f"osm_node_{n}" for n in nodes.index],
            "name": None,
            "lat": nodes.geometry.y.values,
            "lon": nodes.geometry.x.values,
        }
    )
    log.info("OSM base points: %d candidates from drive network", len(pbs))
    return _classify_pbs(pbs).reset_index(drop=True), g


def travel_times_osm(g, pbs: pd.DataFrame, cells: pd.DataFrame):
    """Sparse travel minutes over the drive graph: nearest-node snapping +
    single-source Dijkstra in seconds of travel_time. Requires networkx."""
    import networkx as nx
    import osmnx as ox

    g = ox.add_edge_speeds(g)
    g = ox.add_edge_travel_times(g)

    pb_nodes = ox.distance.nearest_nodes(g, pbs["lon"].to_numpy(), pbs["lat"].to_numpy())
    cell_nodes = ox.distance.nearest_nodes(g, cells["lon"].to_numpy(), cells["lat"].to_numpy())
    node_to_cells: dict[int, list[int]] = {}
    for i, n in enumerate(cell_nodes):
        node_to_cells.setdefault(int(n), []).append(i)

    cutoff_s = config.TRAVEL_CUTOFF_MIN * 60.0
    rows = []
    for j, src in enumerate(pb_nodes):
        lengths = nx.single_source_dijkstra_path_length(
            g, int(src), cutoff=cutoff_s, weight="travel_time"
        )
        for node, secs in lengths.items():
            for i in node_to_cells.get(node, ()):
                car_min = secs / 60.0
                rows.append((j, i, round(car_min, 2), round(car_min * config.MOTO_TIME_FACTOR, 2)))
    pb_to_cell = pd.DataFrame(
        rows, columns=["pb_id", "cell_id", "car_minutes", "moto_minutes"]
    ).drop_duplicates(["pb_id", "cell_id"], keep="first")

    pb_rows = []
    for j, src in enumerate(pb_nodes):
        lengths = nx.single_source_dijkstra_path_length(
            g, int(src), cutoff=config.PB_TO_PB_CAP_MIN * 60.0, weight="travel_time"
        )
        for jp, dst in enumerate(pb_nodes):
            if jp != j and int(dst) in lengths:
                car_min = lengths[int(dst)] / 60.0
                pb_rows.append(
                    (j, jp, round(car_min, 2), round(car_min * config.MOTO_TIME_FACTOR, 2))
                )
    pb_to_pb = pd.DataFrame(
        pb_rows, columns=["from_pb_id", "to_pb_id", "car_minutes", "moto_minutes"]
    )
    return pb_to_cell, pb_to_pb


def travel_times_haversine(
    pbs: pd.DataFrame, cells: pd.DataFrame
) -> tuple[pd.DataFrame, pd.DataFrame]:
    """Sparse (pb, cell) and (pb, pb) travel minutes via haversine*circuity."""
    d = (
        _haversine_km(
            cells["lat"].to_numpy()[:, None],
            cells["lon"].to_numpy()[:, None],
            pbs["lat"].to_numpy()[None, :],
            pbs["lon"].to_numpy()[None, :],
        )
        * config.CIRCULARITY
    )
    car_min = d / config.CAR_SPEED_KMH * 60.0
    ii, jj = np.nonzero(car_min <= config.TRAVEL_CUTOFF_MIN)
    pb_to_cell = pd.DataFrame(
        {
            "pb_id": jj,
            "cell_id": ii,
            "car_minutes": np.round(car_min[ii, jj], 2),
            "moto_minutes": np.round(car_min[ii, jj] * config.MOTO_TIME_FACTOR, 2),
        }
    )

    dpp = (
        _haversine_km(
            pbs["lat"].to_numpy()[:, None],
            pbs["lon"].to_numpy()[:, None],
            pbs["lat"].to_numpy()[None, :],
            pbs["lon"].to_numpy()[None, :],
        )
        * config.CIRCULARITY
    )
    np.fill_diagonal(dpp, np.inf)
    car_pp = dpp / config.CAR_SPEED_KMH * 60.0
    order = np.argsort(car_pp, axis=1)
    rows = []
    for j in range(len(pbs)):
        for nb in order[j, : config.PB_TO_PB_NEIGHBORS]:
            if car_pp[j, nb] <= config.PB_TO_PB_CAP_MIN:
                rows.append(
                    (
                        j,
                        int(nb),
                        round(car_pp[j, nb], 2),
                        round(car_pp[j, nb] * config.MOTO_TIME_FACTOR, 2),
                    )
                )
    pb_to_pb = pd.DataFrame(rows, columns=["from_pb_id", "to_pb_id", "car_minutes", "moto_minutes"])
    return pb_to_cell, pb_to_pb

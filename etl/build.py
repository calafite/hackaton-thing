"""Pure instance assembly: incidents -> H3 microzones -> base points ->
travel lists -> schema-conformant instance dict. No I/O beyond the region/
enclave inputs it is handed.
"""

from __future__ import annotations

import logging

import geopandas as gpd
import h3
import numpy as np
import pandas as pd
from shapely.geometry import box

from etl import config

log = logging.getLogger(__name__)


def winsorized_norm(values: pd.Series) -> pd.Series:
    """min-max normalise to [0, 1] with the P99 cap as the scale upper bound."""
    v = values.astype(float)
    lo, hi = v.min(), v.quantile(0.99)
    if hi <= lo:
        return pd.Series(0.0, index=v.index)
    return ((v - lo) / (hi - lo)).clip(0.0, 1.0)


def _enclave_union():
    if not config.ENCLAVE_BOXES:
        return None
    return gpd.GeoSeries(
        [box(e["lon"][0], e["lat"][0], e["lon"][1], e["lat"][1]) for e in config.ENCLAVE_BOXES],
        crs="EPSG:4326",
    ).union_all()


def assign_regions(points: gpd.GeoDataFrame, regions: gpd.GeoDataFrame | None) -> pd.Series:
    """region_id per point: within-polygon, else nearest delegacia centroid,
    else the global 'unassigned' region."""
    if regions is None or regions.empty:
        return pd.Series("unassigned", index=points.index)
    joined = gpd.sjoin(
        points[["geometry"]], regions[["region_id", "geometry"]], predicate="within", how="left"
    )
    joined = joined[~joined.index.duplicated(keep="first")]
    region_id = joined["region_id"].reindex(points.index)
    missing = region_id.isna()
    if missing.any():
        # nearest-join in projected CRS so "nearest" means metres, not degrees
        centroids = regions.geometry.to_crs("EPSG:3857").centroid
        pts = points.loc[missing, "geometry"].to_crs("EPSG:3857")
        right = centroids.to_frame("geometry").join(regions["region_id"])
        dist = gpd.sjoin_nearest(pts.to_frame(), right, how="left")["region_id"]
        region_id.loc[missing] = dist.groupby(level=0).first().reindex(pts.index)
    return region_id.fillna("unassigned")


def build_microzones(incidents: pd.DataFrame, regions: gpd.GeoDataFrame | None) -> pd.DataFrame:
    """Aggregate incidents into H3 res-9 demand microzones (spec 02 §1.1)."""
    inc = incidents.copy()
    inc["h3_index"] = [
        h3.latlng_to_cell(lat, lon, config.H3_RESOLUTION)
        for lat, lon in zip(inc["lat"], inc["lon"], strict=True)
    ]
    inc["is_circulation"] = inc["tipolocal"].isin(config.CIRCULATION_TIPOLOCAIS)
    inc["is_favela"] = inc["tipolocal"].isin(config.FAVELA_TIPOLOCAIS)

    agg = inc.groupby("h3_index").agg(
        weighted_crimes=("weight", "sum"),
        n_incidents=("weight", "size"),
        circulation_count=("is_circulation", "sum"),
        favela_count=("is_favela", "sum"),
        modal_delegacia=("delegacia", lambda s: s.mode().iat[0] if s.notna().any() else None),
    )
    cells = agg.reset_index()
    coords = np.array([h3.cell_to_latlng(c) for c in cells["h3_index"]])
    cells["lat"], cells["lon"] = coords[:, 0], coords[:, 1]

    geo = gpd.GeoDataFrame(
        cells, geometry=gpd.points_from_xy(cells["lon"], cells["lat"]), crs="EPSG:4326"
    )
    cells["region_id"] = assign_regions(geo, regions)
    fallback = cells["region_id"] == "unassigned"
    if fallback.any() and regions is not None:
        slug = {r["ssp_name"]: r["region_id"] for _, r in regions.iterrows()}
        cells.loc[fallback, "region_id"] = (
            cells.loc[fallback, "modal_delegacia"].map(slug).fillna("unassigned")
        )

    # Zone tier: enclave polygon or favela-share heuristic -> HighArmedRisk.
    enclave = _enclave_union()
    in_enclave = geo.geometry.within(enclave) if enclave is not None else False
    favela_har = (
        cells["favela_count"] / cells["n_incidents"].clip(lower=1) >= config.FAVELA_MIN_SHARE
    ) & (cells["favela_count"] >= config.FAVELA_MIN_INCIDENTS)
    cells["zone_tier"] = np.where(
        pd.Series(in_enclave, index=cells.index) | favela_har,
        "HighArmedRisk",
        "RegularUrban",
    )

    # Context components (spec 02 §3): delegacia population density, in-data
    # circulation proxy; vulnerability layer missing -> zeros (logged upstream).
    if regions is not None and not regions["population"].isna().all():
        areas_km2 = regions.geometry.to_crs("EPSG:3857").area / 1e6
        pop_density = regions["population"].fillna(0.0) / areas_km2.clip(lower=1e-9)
        pop_area = pd.Series(pop_density.values, index=regions["region_id"])
        cells["pop_density_norm"] = winsorized_norm(cells["region_id"].map(pop_area).fillna(0.0))
    else:
        cells["pop_density_norm"] = 0.0
    cells["circulation_poi_norm"] = winsorized_norm(cells["circulation_count"])
    cells["vulnerability_norm"] = 0.0

    cells = cells.sort_values("weighted_crimes", ascending=False).reset_index(drop=True)
    cells["cell_id"] = cells.index
    log.info(
        "microzones: %d cells (%d HighArmedRisk), weighted_crimes sum %.0f",
        len(cells),
        int((cells["zone_tier"] == "HighArmedRisk").sum()),
        cells["weighted_crimes"].sum(),
    )
    return cells


def build_base_points(
    pbs: pd.DataFrame, cells: pd.DataFrame, regions: gpd.GeoDataFrame | None
) -> pd.DataFrame:
    geo = gpd.GeoDataFrame(
        pbs, geometry=gpd.points_from_xy(pbs["lon"], pbs["lat"]), crs="EPSG:4326"
    )
    pbs = pbs.copy()
    pbs["region_id"] = assign_regions(geo, regions)
    pbs["pb_id"] = range(len(pbs))
    return pbs


def add_perimeter_factors(
    pb_to_cell: pd.DataFrame, pbs: pd.DataFrame, cells: pd.DataFrame
) -> pd.DataFrame:
    """gamma_perim attenuation of perimeter PBs into border HighArmedRisk cells."""
    har_cells = set(cells.loc[cells["zone_tier"] == "HighArmedRisk", "cell_id"])
    perim_pbs = set(pbs.loc[pbs["is_perimeter_access"], "pb_id"])
    mask = pb_to_cell["pb_id"].isin(perim_pbs) & pb_to_cell["cell_id"].isin(har_cells)
    pb_to_cell = pb_to_cell.copy()
    pb_to_cell["perimeter_factor"] = np.where(mask, config.GAMMA_PERIMETER, 1.0)
    return pb_to_cell


def _regions_json(
    regions: gpd.GeoDataFrame | None, cells: pd.DataFrame, pbs: pd.DataFrame
) -> list[dict]:
    # No doctrine region cap exists; the schema requires a finite integer, so
    # emit the tightest non-binding bound: the summed stacking capacity of the
    # region's base points (1 when a region has no PBs to stack on).
    pb_capacity = pbs.groupby("region_id")["max_units"].sum()
    pop_density = {}
    if (
        regions is not None
        and not regions.empty
        and "population" in regions.columns
        and not regions["population"].isna().all()
    ):
        density = regions["population"].fillna(0.0) / (
            regions.geometry.to_crs("EPSG:3857").area / 1e6
        ).clip(lower=1e-9)
        pop_density = dict(zip(regions["region_id"], density, strict=True))
    keep = regions.set_index("region_id") if regions is not None and not regions.empty else None
    out = []
    for rid in sorted(cells["region_id"].unique()):
        region = {
            "region_id": rid,
            "name": str(keep.loc[rid, "name"]) if keep is not None and rid in keep.index else rid,
            "coverage_floor": config.REGION_COVERAGE_FLOOR,
            "max_response_min": config.REGION_MAX_RESPONSE_MIN,
            "max_units": int(max(pb_capacity.get(rid, 0), 1)),
        }
        if rid in pop_density:
            region["pop_density"] = round(float(pop_density[rid]), 1)
        out.append(region)
    return out


def stacking_capacity(
    pbs: pd.DataFrame, pb_to_cell: pd.DataFrame, cells: pd.DataFrame
) -> pd.DataFrame:
    """Raise base-point max_units where the nearby demand is high.

    Dense, high-crime surroundings may need several vehicles at one base point.
    Local demand = sum of weighted_crimes x (0.5 + pop_density_norm) over cells
    within config.STACK_RADIUS_MIN car minutes; its quantile picks the capacity.
    Doctrinal capacities already set on the frame are never lowered.
    """
    weight = (cells["weighted_crimes"] * (0.5 + cells["pop_density_norm"])).set_axis(
        cells["cell_id"]
    )
    near = pb_to_cell[pb_to_cell["car_minutes"] <= config.STACK_RADIUS_MIN]
    local = near["cell_id"].map(weight).groupby(near["pb_id"]).sum()
    local = pbs["pb_id"].map(local).fillna(0.0)
    rank = local.rank(pct=True, method="max")
    capacity = pd.Series(config.STACK_QUANTILES[-1][1], index=pbs.index)
    for cut, units in reversed(config.STACK_QUANTILES):
        capacity = capacity.where(rank > cut, units)
    out = pbs.copy()
    out["max_units"] = np.maximum(out["max_units"].astype(int), capacity.astype(int))
    return out


def assemble(
    cells: pd.DataFrame,
    pbs: pd.DataFrame,
    pb_to_cell: pd.DataFrame,
    pb_to_pb: pd.DataFrame,
    regions: gpd.GeoDataFrame | None,
    meta: dict,
) -> dict:
    pbs = stacking_capacity(pbs, pb_to_cell, cells)
    return {
        "schema": 1,
        "metadata": meta,
        "unit_catalog": config.unit_catalog(),
        "regions": _regions_json(regions, cells, pbs),
        "microzones": [
            {
                "cell_id": int(r.cell_id),
                "h3_index": r.h3_index,
                "lat": round(float(r.lat), 7),
                "lon": round(float(r.lon), 7),
                "region_id": r.region_id,
                "zone_tier": r.zone_tier,
                "weighted_crimes": round(float(r.weighted_crimes), 3),
                "pop_density_norm": round(float(r.pop_density_norm), 4),
                "circulation_poi_norm": round(float(r.circulation_poi_norm), 4),
                "vulnerability_norm": round(float(r.vulnerability_norm), 4),
            }
            for r in cells.itertuples()
        ],
        "base_points": [
            {
                "pb_id": int(r.pb_id),
                "external_id": r.external_id,
                "name": r.name if isinstance(r.name, str) else str(r.external_id),
                "lat": round(float(r.lat), 7),
                "lon": round(float(r.lon), 7),
                "region_id": r.region_id,
                "zone_tier": r.zone_tier,
                "is_perimeter_access": bool(r.is_perimeter_access),
                "allowed_unit_types": list(r.allowed_unit_types),
                "min_paired_units": int(r.min_paired_units),
                "max_units": int(r.max_units),
            }
            for r in pbs.itertuples()
        ],
        "travel_pb_to_cell": pb_to_cell.to_dict("records"),
        "travel_pb_to_pb": pb_to_pb.to_dict("records"),
    }


def downsample(instance: dict, max_cells: int = 200, max_pbs: int = 80) -> dict:
    """Contiguous sub-instance for the MILP oracle: the densest-demand region,
    cells capped by demand, PBs clipped to the cells' padded bounding box."""
    cells = pd.DataFrame(instance["microzones"])
    totals = cells.groupby("region_id")["weighted_crimes"].sum()
    rid = totals.idxmax()
    sub = cells[cells["region_id"] == rid].nlargest(max_cells, "weighted_crimes")
    if len(sub) < max_cells:  # pad with next-best cells anywhere
        sub = pd.concat(
            [
                sub,
                cells[~cells["cell_id"].isin(sub["cell_id"])].nlargest(
                    max_cells - len(sub), "weighted_crimes"
                ),
            ]
        )

    # PBs are chosen by connectivity, not bounding box: greedy max-coverage
    # over the selected cells' weighted demand, so every reachable cell keeps
    # at least one serving PB (equity floors stay achievable in the small
    # instance) instead of only the dense-core PBs surviving a demand ranking.
    p2c_full = pd.DataFrame(instance["travel_pb_to_cell"])
    demand_of = sub.set_index("cell_id")["weighted_crimes"]
    reach = p2c_full[p2c_full["cell_id"].isin(demand_of.index)].copy()
    reach["w"] = reach["cell_id"].map(demand_of)

    cells_by_pb = reach.groupby("pb_id").apply(
        lambda g: list(zip(g["cell_id"], g["w"], strict=False)), include_groups=False
    ).to_dict()
    uncovered = dict(demand_of)  # cell_id -> demand not yet coverable
    keep_ids: list[int] = []
    remaining = set(cells_by_pb)
    while remaining and len(keep_ids) < max_pbs:
        best_pb, best_gain, best_total = -1, 0.0, 0.0
        for pb in remaining:
            gain, total = 0.0, 0.0
            for cid, w in cells_by_pb[pb]:
                total += w
                if cid in uncovered:
                    gain += uncovered[cid]
            if (gain, total) > (best_gain, best_total):
                best_pb, best_gain, best_total = pb, gain, total
        if best_pb < 0:
            break
        keep_ids.append(best_pb)
        remaining.discard(best_pb)
        for cid, _w in cells_by_pb[best_pb]:
            uncovered.pop(cid, None)

    pbs = pd.DataFrame(instance["base_points"])
    keep_pb = pbs[pbs["pb_id"].isin(keep_ids)]
    if len(keep_pb) < max_pbs:  # pad with unconnected PBs (may be edge-less)
        extra = pbs[~pbs["pb_id"].isin(keep_ids)].head(max_pbs - len(keep_pb))
        keep_pb = pd.concat([keep_pb, extra])

    cell_map = {old: new for new, old in enumerate(sub["cell_id"])}
    pb_map = {old: new for new, old in enumerate(keep_pb["pb_id"])}
    sub = sub.assign(cell_id=sub["cell_id"].map(cell_map))
    keep_pb = keep_pb.assign(pb_id=keep_pb["pb_id"].map(pb_map))

    p2c = pd.DataFrame(instance["travel_pb_to_cell"])
    p2c = p2c[p2c["pb_id"].isin(pb_map) & p2c["cell_id"].isin(cell_map)]
    p2c["pb_id"], p2c["cell_id"] = p2c["pb_id"].map(pb_map), p2c["cell_id"].map(cell_map)
    p2p = pd.DataFrame(instance["travel_pb_to_pb"])
    p2p = p2p[p2p["from_pb_id"].isin(pb_map) & p2p["to_pb_id"].isin(pb_map)]
    p2p["from_pb_id"], p2p["to_pb_id"] = p2p["from_pb_id"].map(pb_map), p2p["to_pb_id"].map(pb_map)

    out = dict(instance)
    out["metadata"] = dict(instance["metadata"])
    out["metadata"]["instance_id"] += "-small"
    if "reference_fleet_size" in out["metadata"]:
        # Same vehicle density as the full city, on the share of cells kept.
        share = len(sub) / max(len(instance["microzones"]), 1)
        out["metadata"]["reference_fleet_size"] = max(
            1, round(out["metadata"]["reference_fleet_size"] * share)
        )
    out["unit_catalog"] = config.unit_catalog(config.FLEET_COUNTS_SMALL)
    out["regions"] = [r for r in instance["regions"] if r["region_id"] in set(sub["region_id"])]
    out["microzones"] = sub.to_dict("records")
    out["base_points"] = keep_pb.to_dict("records")
    out["travel_pb_to_cell"] = p2c.to_dict("records")
    out["travel_pb_to_pb"] = p2p.to_dict("records")
    log.info("downsampled instance: %d cells x %d PBs", len(sub), len(keep_pb))
    return out


def base_metadata(instance_id: str) -> dict:
    # Schema-sanctioned fields only — the contract forbids additional
    # metadata properties. Provenance (shift, routing, notes) is logged.
    return {
        "instance_id": instance_id,
        "region_name": "sao-paulo",
        "data_source": "ssp_sp+dadoscrimesp",
        "synthetic_fallback_used": False,
        "demand_epsilon_base": config.DEMAND_EPSILON_BASE,
        "reference_fleet_size": config.REFERENCE_FLEET_SIZE,
    }

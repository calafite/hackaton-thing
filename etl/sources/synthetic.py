"""Synthetic offline fallback: a small São-Paulo-like instance (grid city,
two crime hotspots, one HighArmedRisk enclave) so tests and the demo run
with zero external inputs. Always announced loudly by the pipeline.
"""

from __future__ import annotations

import numpy as np

from etl import config

_LAT0, _LON0 = -23.55, -46.63  # Praça da Sé


def generate(seed: int = 1, n_cells: int = 120, n_pbs: int = 48) -> dict:
    rng = np.random.default_rng(seed)
    hx, hy = 0.006, 0.008  # ~0.6 x 0.8 km cells

    regions = [
        {
            "region_id": "north",
            "name": "Setor Norte",
            "coverage_floor": 0.60,
            "max_response_min": 6.0,
            "max_units": None,
        },
        {
            "region_id": "center",
            "name": "Centro",
            "coverage_floor": 0.60,
            "max_response_min": 6.0,
            "max_units": None,
        },
        {
            "region_id": "south",
            "name": "Setor Sul",
            "coverage_floor": 0.60,
            "max_response_min": 6.0,
            "max_units": None,
        },
    ]
    hotspots = [(-23.550, -46.635), (-23.575, -46.610)]
    enclave = {"lat": (-23.590, -23.575), "lon": (-46.640, -46.620)}

    def demand(lat, lon):
        d = sum(
            60.0
            * np.exp(-((lat - hlat) ** 2 / (2 * 0.008**2) + (lon - hlon) ** 2 / (2 * 0.010**2)))
            for hlat, hlon in hotspots
        )
        return max(0.2, d + rng.uniform(0, 2.0))

    microzones = []
    cid = 0
    for gy in range(12):
        for gx in range(10):
            if cid >= n_cells:
                break
            lat = _LAT0 + (gy - 6) * hy
            lon = _LON0 + (gx - 5) * hx
            in_enclave = (
                enclave["lat"][0] <= lat <= enclave["lat"][1]
                and enclave["lon"][0] <= lon <= enclave["lon"][1]
            )
            region = "north" if gy < 4 else "center" if gy < 8 else "south"
            microzones.append(
                {
                    "cell_id": cid,
                    "h3_index": "synthetic",
                    "lat": round(lat, 6),
                    "lon": round(lon, 6),
                    "region_id": region,
                    "zone_tier": "HighArmedRisk" if in_enclave else "RegularUrban",
                    "weighted_crimes": round(float(demand(lat, lon)), 3),
                    "pop_density_norm": round(float(rng.uniform(0, 1)), 3),
                    "circulation_poi_norm": round(float(rng.uniform(0, 1)), 3),
                    "vulnerability_norm": round(float(rng.uniform(0, 1)), 3),
                }
            )
            cid += 1

    base_points = []
    for j in range(n_pbs):
        lat = _LAT0 + rng.uniform(-6 * hy, 6 * hy)
        lon = _LON0 + rng.uniform(-5 * hx, 5 * hx)
        in_enclave = (
            enclave["lat"][0] <= lat <= enclave["lat"][1]
            and enclave["lon"][0] <= lon <= enclave["lon"][1]
        )
        # Distance to the enclave boundary on either side <= 300 m (~0.003 deg).
        if in_enclave:
            d_edge = min(
                lat - enclave["lat"][0],
                enclave["lat"][1] - lat,
                lon - enclave["lon"][0],
                enclave["lon"][1] - lon,
            )
        else:
            dx = max(enclave["lon"][0] - lon, 0.0, lon - enclave["lon"][1])
            dy = max(enclave["lat"][0] - lat, 0.0, lat - enclave["lat"][1])
            d_edge = float(np.hypot(dx, dy))
        near = d_edge <= 0.003
        interior = in_enclave and not near
        base_points.append(
            {
                "pb_id": j,
                "external_id": f"syn_pb_{j}",
                "name": f"syn_pb_{j}",
                "lat": round(lat, 6),
                "lon": round(lon, 6),
                "region_id": "center",
                "zone_tier": "HighArmedRisk" if in_enclave else "RegularUrban",
                "is_perimeter_access": bool(near),
                "allowed_unit_types": (
                    ["TacticalUnit"]
                    if interior
                    else ["StandardPatrol", "MotoPatrol", "TacticalUnit"]
                ),
                "min_paired_units": 2 if interior else 1,
                "max_units": 2,
            }
        )

    def minutes(a_lat, a_lon, b_lat, b_lon):
        d_km = np.hypot((a_lat - b_lat) * 111.0, (a_lon - b_lon) * 111.0)
        return d_km * config.CIRCULARITY / config.CAR_SPEED_KMH * 60.0

    travel_pb_to_cell, travel_pb_to_pb = [], []
    har_cells = {c["cell_id"] for c in microzones if c["zone_tier"] == "HighArmedRisk"}
    for pb in base_points:
        for c in microzones:
            car = minutes(pb["lat"], pb["lon"], c["lat"], c["lon"])
            if car <= config.TRAVEL_CUTOFF_MIN:
                travel_pb_to_cell.append(
                    {
                        "pb_id": pb["pb_id"],
                        "cell_id": c["cell_id"],
                        "car_minutes": round(car, 2),
                        "moto_minutes": round(car * config.MOTO_TIME_FACTOR, 2),
                        "perimeter_factor": (
                            config.GAMMA_PERIMETER
                            if pb["is_perimeter_access"] and c["cell_id"] in har_cells
                            else 1.0
                        ),
                    }
                )
        for other in base_points:
            if other["pb_id"] > pb["pb_id"]:
                car = minutes(pb["lat"], pb["lon"], other["lat"], other["lon"])
                if car <= config.PB_TO_PB_CAP_MIN:
                    travel_pb_to_pb.append(
                        {
                            "from_pb_id": pb["pb_id"],
                            "to_pb_id": other["pb_id"],
                            "car_minutes": round(car, 2),
                            "moto_minutes": round(car * config.MOTO_TIME_FACTOR, 2),
                        }
                    )

    # The schema needs a finite integer cap; use the non-binding bound (summed
    # base-point capacity), as the real pipeline does.
    for region in regions:
        region["max_units"] = max(
            1, sum(pb["max_units"] for pb in base_points if pb["region_id"] == region["region_id"])
        )
    return {
        "schema": 1,
        "metadata": {
            "instance_id": "synthetic-grid-v1",
            "region_name": "synthetic",
            "data_source": "synthetic",
            "synthetic_fallback_used": True,
            "demand_epsilon_base": config.DEMAND_EPSILON_BASE,
            "reference_fleet_size": 60,
        },
        "unit_catalog": config.unit_catalog(config.FLEET_COUNTS_SMALL),
        "regions": regions,
        "microzones": microzones,
        "base_points": base_points,
        "travel_pb_to_cell": travel_pb_to_cell,
        "travel_pb_to_pb": travel_pb_to_pb,
    }

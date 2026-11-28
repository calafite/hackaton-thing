import numpy as np
import pandas as pd

from etl import hex_instance, schema


def _hexes() -> pd.DataFrame:
    rows = []
    for k, h3 in enumerate(["88a8100c33fffff", "88a8100c31fffff", "88a8100c35fffff"]):
        row = {"h3": h3, "lat": -23.5 - k / 100, "lon": -46.6, "area_km2": 0.7,
               "distrito": "Sé" if k < 2 else None, "n_ocorrencias": 10 * k,
               "peso_severidade": 30.0 * k, "n_favela": 0, "populacao": 1000.0 * (k + 1),
               "pop_densidade_km2": 1400.0 * (k + 1), "pode_posicionar": k != 1}
        row.update({f"peso_{b}": 7.5 * k for b in hex_instance.TIME_BANDS})
        rows.append(row)
    return pd.DataFrame(rows)


def test_convert_is_schema_valid_and_respects_masks():
    t = np.array([[0.5, 4.0, 20.0], [4.0, 0.5, 6.0], [20.0, 6.0, 0.5]], dtype=np.float32)
    inst = hex_instance.convert(_hexes(), t, np.array([True, True, True]), time_factor=1.0,
                                pb_max_units=1, fleet_total=3200)
    schema.validate(inst)

    assert [m["weighted_crimes"] for m in inst["microzones"]] == [60.0, 30.0, 0.0]
    assert {b["external_id"] for b in inst["base_points"]} == {"88a8100c33fffff", "88a8100c35fffff"}
    assert {r["name"] for r in inst["regions"]} == {"Sé", hex_instance.NO_REGION}
    assert sum(u["available_units"] for u in inst["unit_catalog"]) == 3200
    assert max(e["car_minutes"] for e in inst["travel_pb_to_cell"]) <= 14.0


def test_cells_without_road_are_dropped():
    t = np.full((3, 3), 5.0, dtype=np.float32)
    inst = hex_instance.convert(_hexes(), t, np.array([True, True, False]), time_factor=2.0,
                                pb_max_units=1, fleet_total=None)
    assert len(inst["microzones"]) == 2 and len(inst["base_points"]) == 1
    assert {e["car_minutes"] for e in inst["travel_pb_to_cell"]} == {10.0}


def test_pb_to_pb_emits_both_directions_with_their_own_times():
    hexes = _hexes()
    hexes["pode_posicionar"] = True
    t = np.array([[0.5, 4.0, 9.0], [20.0, 0.5, 6.0], [9.0, np.inf, 0.5]], dtype=np.float32)
    inst = hex_instance.convert(hexes, t, np.array([True, True, True]), time_factor=1.0,
                                pb_max_units=1, fleet_total=None)
    ids = {b["external_id"]: b["pb_id"] for b in inst["base_points"]}
    a, b, c = (ids[h] for h in hexes["h3"])
    edges = {(e["from_pb_id"], e["to_pb_id"]): e["car_minutes"] for e in inst["travel_pb_to_pb"]}
    assert edges == {(a, b): 4.0, (b, a): 20.0, (a, c): 9.0, (c, a): 9.0}


def test_high_armed_risk_follows_the_pipeline_criterion():
    hexes = _hexes()
    hexes["pode_posicionar"] = True
    hexes.loc[1, "n_favela"] = 8  # 8 of 10 incidents in favela-typed places
    hexes.loc[2, ["lat", "lon"]] = [-23.612, -46.723]  # deep inside the Paraisópolis box
    inst = hex_instance.convert(hexes, np.full((3, 3), 5.0, dtype=np.float32),
                                np.array([True, True, True]), time_factor=1.0,
                                pb_max_units=1, fleet_total=None)
    schema.validate(inst)
    tier = {m["h3_index"]: m["zone_tier"] for m in inst["microzones"]}
    assert [tier[h] for h in hexes["h3"]] == ["RegularUrban", "HighArmedRisk", "HighArmedRisk"]
    interior = next(b for b in inst["base_points"] if b["external_id"] == hexes.loc[2, "h3"])
    assert interior["allowed_unit_types"] == ["TacticalUnit"]
    assert (interior["min_paired_units"], interior["max_units"]) == (2, 2)

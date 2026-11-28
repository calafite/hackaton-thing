import pandas as pd

from etl import build


def _incidents() -> pd.DataFrame:
    # Two tight clusters ~300m apart + one isolated point; weights 5.0/1.0.
    rows = []
    for k in range(10):
        rows.append(
            {
                "bo_id": f"A{k}/2026",
                "periodo": "A noite",
                "tipolocal": "Via Pública" if k < 8 else "Terminal/Estação",
                "natureza": "ROUBO - OUTROS",
                "delegacia": "01º D.P. SE",
                "municipio": "S.PAULO",
                "btl": "7ºBPM/M",
                "lat": -23.550 + k * 0.00002,
                "lon": -46.630 + k * 0.00002,
                "weight": 5.0,
            }
        )
    for k in range(4):
        rows.append(
            {
                "bo_id": f"B{k}/2026",
                "periodo": "A noite",
                "tipolocal": "Residência",
                "natureza": "FURTO - OUTROS",
                "delegacia": "01º D.P. SE",
                "municipio": "S.PAULO",
                "btl": "7ºBPM/M",
                "lat": -23.580 + k * 0.00002,
                "lon": -46.600 + k * 0.00002,
                "weight": 1.0,
            }
        )
    return pd.DataFrame(rows)


def test_winsorized_norm_bounds() -> None:
    s = pd.Series([0.0, 1.0, 2.0, 1000.0])
    n = build.winsorized_norm(s)
    assert n.between(0, 1).all()
    assert n.iloc[0] == 0.0


def test_microzones_aggregate_and_fields() -> None:
    cells = build.build_microzones(_incidents(), regions=None)
    assert cells["weighted_crimes"].sum() == 10 * 5.0 + 4 * 1.0
    assert set(cells["zone_tier"]) <= {"RegularUrban", "HighArmedRisk"}
    assert cells["cell_id"].is_unique
    for col in ("pop_density_norm", "circulation_poi_norm", "vulnerability_norm"):
        assert cells[col].between(0, 1).all()


def test_circulation_component_positive() -> None:
    cells = build.build_microzones(_incidents(), regions=None)
    assert cells["circulation_poi_norm"].max() > 0.0


def test_downsample_reindexes() -> None:
    from etl.sources import synthetic

    inst = synthetic.generate(seed=1)
    small = build.downsample(inst, max_cells=60, max_pbs=20)
    assert len(small["microzones"]) <= 60
    assert len(small["base_points"]) <= 20
    cell_ids = {c["cell_id"] for c in small["microzones"]}
    pb_ids = {p["pb_id"] for p in small["base_points"]}
    assert cell_ids == set(range(len(cell_ids)))
    for t in small["travel_pb_to_cell"]:
        assert t["pb_id"] in pb_ids and t["cell_id"] in cell_ids
    for t in small["travel_pb_to_pb"]:
        assert t["from_pb_id"] in pb_ids and t["to_pb_id"] in pb_ids


def test_unit_catalog_declares_fleet_counts() -> None:
    from etl import config

    full = config.unit_catalog()
    assert {u["unit_type"]: u["available_units"] for u in full} == config.FLEET_COUNTS
    partial = config.unit_catalog({"MotoPatrol": 3})
    assert [u["available_units"] for u in partial] == [0, 3, 0]
    assert "available_units" not in config.UNIT_CATALOG[0]

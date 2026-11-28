import pandas as pd

from etl.sources import ssp_sp


def _raw_frame() -> pd.DataFrame:
    return pd.DataFrame(
        {
            "NUM_BO": ["A1", "A1", "A2", "A3", "A4"],
            "ANO_BO": [2026, 2026, 2026, 2026, 2026],
            "DATA_OCORRENCIA_BO": pd.to_datetime(["2026-01-01"] * 5),
            "DESC_PERIODO": ["A noite", "A noite", "A tarde", None, "De madrugada"],
            "DESCR_TIPOLOCAL": ["Via Pública"] * 5,
            "LATITUDE": [-23.55, -23.55, -23.56, "-", -23.57],
            "LONGITUDE": [-46.63, -46.63, -46.64, "-", -46.65],
            "NOME_DELEGACIA_CIRCUNSCRICAO": ["01º D.P. SE"] * 5,
            "NOME_MUNICIPIO_CIRCUNSCRICAO": [
                "S.PAULO",
                "S.PAULO",
                "S.PAULO",
                "S.PAULO",
                "GUARULHOS",
            ],
            "NATUREZA_APURADA": [
                "FURTO - OUTROS",
                "ROUBO - OUTROS",
                "FURTO - OUTROS",
                "FURTO - OUTROS",
                "HOMICÍDIO DOLOSO",
            ],
            "BTL": ["7ºBPM/M"] * 5,
            "COD IBGE": [3550308] * 5,
        }
    )


def test_clean_filters_municipality() -> None:
    out = ssp_sp.clean(_raw_frame())
    assert (out["municipio"] == "S.PAULO").all()
    assert len(out) == 2  # A4 (Guarulhos) and A3 (bad coords) both dropped


def test_clean_drops_invalid_coords() -> None:
    out = ssp_sp.clean(_raw_frame())
    assert out["lat"].notna().all() and out["lon"].notna().all()


def test_dedup_keeps_max_severity() -> None:
    out = ssp_sp.clean(_raw_frame())
    a1 = out[out["bo_id"] == "A1/2026"].iloc[0]
    assert a1["natureza"] == "ROUBO - OUTROS"  # 5.0 beats FURTO's 1.0
    assert a1["weight"] == 5.0

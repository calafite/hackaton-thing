"""SSP-SP Transparencia loader: geocoded boletins de ocorrencia
(SPDadosCriminais_*.xlsx).

Cleaning rules:
- deduplicate on (NUM_BO, ANO_BO) — a single BO can appear under multiple
  natures; we keep the row with the highest severity weight so the worst
  nature determines the incident's demand contribution;
- LATITUDE/LONGITUDE arrive as floats, 0, '-' or NaN — sentinels become NaN
  and rows outside the São Paulo envelope are dropped (drop rate logged);
- municipality filter uses NOME_MUNICIPIO_CIRCUNSCRICAO (where the fact
  happened), not the registering delegacia — DELEGACIA ELETRONICA rows still
  carry a valid circunscricao.
"""

from __future__ import annotations

import logging
from pathlib import Path

import pandas as pd

from etl import config

log = logging.getLogger(__name__)

COLUMNS = [
    "NUM_BO",
    "ANO_BO",
    "DATA_OCORRENCIA_BO",
    "DESC_PERIODO",
    "DESCR_TIPOLOCAL",
    "LATITUDE",
    "LONGITUDE",
    "NOME_DELEGACIA_CIRCUNSCRICAO",
    "NOME_MUNICIPIO_CIRCUNSCRICAO",
    "NATUREZA_APURADA",
    "BTL",
    "COD IBGE",
]

_COORD_SENTINELS = {"-", "", "0", "0.0", "NULL"}


def _norm_coord(series: pd.Series) -> pd.Series:
    s = series.astype("string").str.strip().str.replace(",", ".", regex=False)
    s = s.where(~s.isin(_COORD_SENTINELS))
    return pd.to_numeric(s, errors="coerce")


def load_raw(path: Path, sheets: list[str] | None = None) -> pd.DataFrame:
    """Read the SSP xlsx export. Caches to <path>.parquet beside the source."""
    cache = Path("data/processed") / f"{path.stem}.raw.parquet"
    if cache.exists():
        log.info("using cached parquet %s", cache)
        return pd.read_parquet(cache)

    frames = []
    for sheet in sheets or ["JAN-JUN_2026", "JUL-DEZ_2026"]:
        df = pd.read_excel(path, sheet_name=sheet, usecols=COLUMNS, engine="calamine")
        frames.append(df)
        log.info("read %s: %d rows", sheet, len(df))
    df = pd.concat(frames, ignore_index=True)
    # Coordinates arrive as float/'-'/0 objects; store as string so the cache
    # is type-stable — clean() re-parses them.
    df["LATITUDE"] = df["LATITUDE"].astype("string")
    df["LONGITUDE"] = df["LONGITUDE"].astype("string")
    cache.parent.mkdir(parents=True, exist_ok=True)
    df.to_parquet(cache, index=False)
    log.info("cached raw export -> %s (%d rows)", cache, len(df))
    return df


def clean(df: pd.DataFrame, municipality: str = config.MUNICIPALITY) -> pd.DataFrame:
    """Normalise the raw export into one row per deduplicated incident."""
    bo = df["NUM_BO"].astype("string").str.strip()
    bo = bo.where(bo.notna() & (bo != ""), "row_" + df.index.astype("string"))
    out = pd.DataFrame(
        {
            "bo_id": bo + "/" + df["ANO_BO"].astype("Int64").astype("string"),
            "date": pd.to_datetime(df["DATA_OCORRENCIA_BO"], errors="coerce"),
            "periodo": df["DESC_PERIODO"].astype("string"),
            "tipolocal": df["DESCR_TIPOLOCAL"].astype("string"),
            "natureza": df["NATUREZA_APURADA"].astype("string").str.strip(),
            "delegacia": df["NOME_DELEGACIA_CIRCUNSCRICAO"].astype("string").str.strip(),
            "municipio": df["NOME_MUNICIPIO_CIRCUNSCRICAO"].astype("string").str.strip(),
            "btl": df["BTL"].astype("string"),
            "lat": _norm_coord(df["LATITUDE"]),
            "lon": _norm_coord(df["LONGITUDE"]),
        }
    )

    out["weight"] = out["natureza"].map(config.SEVERITY_WEIGHTS)
    unmapped = out.loc[out["weight"].isna() & out["natureza"].notna(), "natureza"].unique()
    if len(unmapped):
        log.warning(
            "naturezas without severity weight (default %.1f): %s",
            config.DEFAULT_SEVERITY,
            sorted(unmapped.tolist()),
        )
    out["weight"] = out["weight"].fillna(config.DEFAULT_SEVERITY)

    n0 = len(out)
    out = out[out["municipio"].str.upper() == municipality.upper()]
    log.info("municipality filter %s: %d -> %d", municipality, n0, len(out))

    n0 = len(out)
    bbox = config.SP_BBOX
    geo_ok = out["lat"].between(bbox["lat_min"], bbox["lat_max"]) & out["lon"].between(
        bbox["lon_min"], bbox["lon_max"]
    )
    dropped = int((~geo_ok).sum())
    if dropped:
        log.warning(
            "dropping %d incidents with missing/invalid coordinates (%.1f%%)",
            dropped,
            100.0 * dropped / max(n0, 1),
        )
    out = out[geo_ok]

    # Deduplicate: keep the highest-severity nature per BO.
    n0 = len(out)
    out = out.sort_values("weight", ascending=False).drop_duplicates("bo_id")
    if len(out) < n0:
        log.info(
            "deduplicated %d -> %d incidents (%.1f%% merged)",
            n0,
            len(out),
            100.0 * (n0 - len(out)) / n0,
        )

    return out.reset_index(drop=True)


def load_incidents(path: Path, municipality: str = config.MUNICIPALITY) -> pd.DataFrame:
    return clean(load_raw(path), municipality=municipality)

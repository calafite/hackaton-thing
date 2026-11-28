"""dadoscrimesp.com.br loader (CC BY-SA): delegacia-area polygons, official
SSP names and Censo-2022 population — the region partition R and the
population-density component of D_i.

Files are fetched once into data/raw/dadoscrimesp/; offline reuse hits the
cache. Returns None (loudly) when neither network nor cache is available —
the pipeline then falls back to delegacia names from the BO data itself.
"""

from __future__ import annotations

import logging
import unicodedata
from pathlib import Path

import geopandas as gpd
import pandas as pd
import requests

log = logging.getLogger(__name__)

BASE = "https://raw.githubusercontent.com/JeanBR1993/dadoscrimesp-dados/main"
CACHE_DIR = Path("data/raw/dadoscrimesp")


def _fetch(filename: str) -> Path | None:
    cached = CACHE_DIR / filename
    if cached.exists():
        return cached
    try:
        r = requests.get(f"{BASE}/{filename}", timeout=30)
        r.raise_for_status()
    except requests.RequestException as exc:
        log.warning("dadoscrimesp download failed (%s): %s", filename, exc)
        return None
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    cached.write_bytes(r.content)
    log.info("downloaded %s -> %s (%d bytes)", filename, cached, len(r.content))
    return cached


def slugify(name: str) -> str:
    s = unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode()
    s = "".join(c if c.isalnum() else "_" for c in s.lower())
    return "_".join(part for part in s.split("_") if part)


def load_regions() -> gpd.GeoDataFrame | None:
    """Delegacia polygons: region_id, name, ssp_name, zona, population, geometry."""
    gj_path, csv_path = _fetch("delegacias.geojson"), _fetch("delegacias.csv")
    if gj_path is None:
        return None

    regions = gpd.read_file(gj_path)
    if csv_path is not None:
        meta = pd.read_csv(csv_path, dtype={"codigo_delegacia": str})
        regions = regions.merge(
            meta[["codigo_delegacia", "nome_oficial_ssp", "zona", "latitude", "longitude"]],
            on="codigo_delegacia",
            how="left",
        )
    else:
        regions["nome_oficial_ssp"] = None
        regions["zona"] = None
        regions["latitude"] = regions.geometry.centroid.y
        regions["longitude"] = regions.geometry.centroid.x

    regions = regions.rename(columns={"delegacia": "name", "moradores_censo2022": "population"})

    def _rid(code: str) -> str:
        try:
            return f"dp_{int(code):03d}"
        except (TypeError, ValueError):
            return f"dp_{slugify(str(code))}"  # e.g. 'congonhas'

    regions["region_id"] = regions["codigo_delegacia"].map(_rid)
    if regions["population"].isna().all():
        log.warning("delegacia population unavailable — pop_density_norm will be 0")
    regions = regions.rename(columns={"nome_oficial_ssp": "ssp_name"})
    return regions[
        ["region_id", "name", "ssp_name", "zona", "population", "latitude", "longitude", "geometry"]
    ]

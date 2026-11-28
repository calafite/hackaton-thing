"""SSP-SP boletins de ocorrência -> dataset por hexágono H3 r8 (malha do município).

Uso:
    python -m etl.hex_dataset --xlsx data/raw/SPDadosCriminais_2026.xlsx \
        --grid data/raw/malha_hex_sp_h3r8.geojson --out data/processed/hex_r8

Regras:
- todas as naturezas; ocorrência = (NUM_BO, ANO_BO) deduplicado. Contagens por
  natureza contam pares (BO, natureza) distintos;
- peso do BO = maior severidade entre suas naturezas (etl.config.SEVERITY_WEIGHTS);
- faixa horária pela HORA_OCORRENCIA_BO; sem hora, cai para DESC_PERIODO; sem
  nenhum dos dois, faixa "incerta" (entra no total, não nas faixas);
- célula pelo lat/lon do BO; BOs sem coordenada (a SSP oculta, p.ex., crimes
  sexuais) ou com coordenada fora da malha são descartados e contados no
  relatório — a malha subestima essas naturezas;
- w_* = peso suavizado (alpha*célula + (1-alpha)*média dos vizinhos do anel 1)
  normalizado para somar 1; perigosa = w_total no percentil >= DANGER_PCTL.

Contexto (opcional; pulado com aviso se os arquivos não existirem):
- população: Censo 2022 por setor (IBGE v0001) sobre a malha de setores do
  GeoSampa, interpolada por área e reescalada para POP_TARGET;
- frac_agua / frac_parque: fração da célula coberta por massa d'água + represas
  (nível máximo) / parques e unidades de conservação (GeoSampa);
  pode_posicionar = frac_agua + frac_parque < BLOCK_FRAC, ou população >=
  URBAN_MIN_POP (célula de borda de represa/parque, mas com ruas habitadas);
- distrito, zona, batalhão e companhia oficiais pelo centroide da célula;
- wz_* = W_POP*pop/Σpop + W_CRIME*w_* (peso de risco final por faixa, soma 1).
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import logging
from pathlib import Path

import geopandas as gpd
import h3
import numpy as np
import pandas as pd
from python_calamine import CalamineWorkbook

from etl import config

log = logging.getLogger(__name__)

H3_RES = 8
SHEETS = ["JAN-JUN_2026", "JUL-DEZ_2026"]
COLUMNS = [
    "NUM_BO", "ANO_BO", "DATA_OCORRENCIA_BO", "HORA_OCORRENCIA_BO", "DESC_PERIODO",
    "DESCR_TIPOLOCAL", "LATITUDE", "LONGITUDE", "NOME_DELEGACIA_CIRCUNSCRICAO",
    "NOME_MUNICIPIO_CIRCUNSCRICAO", "NATUREZA_APURADA", "CMD", "BTL", "CIA",
]
TIME_BANDS = {"madrugada": (0, 6), "manha": (6, 12), "tarde": (12, 18), "noite": (18, 24)}
PERIODO_TO_BAND = {
    "De madrugada": "madrugada", "Pela manhã": "manha", "A tarde": "tarde", "A noite": "noite",
}
CRS_M = "EPSG:31983"
POP_TARGET = 11_911_337
BLOCK_FRAC = 0.5
URBAN_MIN_POP = 1000
W_POP, W_CRIME = 0.5, 0.5
PARAMS = {
    "frota_viaturas": 3200,
    "T_min_s": 5,
    "T_max_min": 20,
    "consumo_km_l": 10.0,
    "preco_litro_brl": 6.34,
    "custo_brl_km": round(6.34 / 10.0, 3),
}
GEOSAMPA = Path("data/raw/geosampa")
IBGE_CSV = Path("data/raw/ibge/Agregados_por_setores_basico_BR.csv")
SMOOTH_ALPHA = 0.5
DANGER_PCTL = 90.0
NULLS = {"", "NULL", "-", "None"}


def _cell(v) -> str | None:
    if v is None:
        return None
    if isinstance(v, float) and v.is_integer():
        v = int(v)
    if isinstance(v, dt.time):
        return v.strftime("%H:%M:%S")
    if isinstance(v, (dt.date, dt.datetime)):
        return v.isoformat()[:10]
    s = str(v).strip()
    return None if s in NULLS else s


def read_xlsx(path: Path, cache: Path) -> pd.DataFrame:
    """Streams the export (≈140 MB) sheet by sheet; caches the needed columns as
    all-string parquet so mixed-type columns (HORA as time/str) are stable."""
    if cache.exists():
        log.info("cache %s", cache)
        return pd.read_parquet(cache)
    wb = CalamineWorkbook.from_path(str(path))
    frames = []
    for name in SHEETS:
        rows = wb.get_sheet_by_name(name).iter_rows()
        header = [str(h).strip() for h in next(rows)]
        idx = [header.index(c) for c in COLUMNS]
        data = [[_cell(r[i]) for i in idx] for r in rows]
        frames.append(pd.DataFrame(data, columns=COLUMNS, dtype="string"))
        log.info("%s: %d linhas", name, len(data))
    df = pd.concat(frames, ignore_index=True)
    cache.parent.mkdir(parents=True, exist_ok=True)
    df.to_parquet(cache, index=False)
    return df


def _coord(s: pd.Series) -> pd.Series:
    x = pd.to_numeric(s.str.replace(",", ".", regex=False), errors="coerce")
    return x.where(x != 0)


def _band_from_hour(h: pd.Series) -> pd.Series:
    out = pd.Series(pd.NA, index=h.index, dtype="string")
    for band, (a, b) in TIME_BANDS.items():
        out[(h >= a) & (h < b)] = band
    return out


def prepare(raw: pd.DataFrame, grid_cells: set[str]) -> tuple[pd.DataFrame, dict]:
    rep: dict = {"linhas_brutas": len(raw)}
    df = pd.DataFrame({
        "bo": raw["NUM_BO"].fillna("") + "/" + raw["ANO_BO"].fillna(""),
        "natureza": raw["NATUREZA_APURADA"].str.strip(),
        "lat": _coord(raw["LATITUDE"]),
        "lon": _coord(raw["LONGITUDE"]),
        "hora": pd.to_numeric(raw["HORA_OCORRENCIA_BO"].str.slice(0, 2), errors="coerce"),
        "periodo": raw["DESC_PERIODO"],
        "tipolocal": raw["DESCR_TIPOLOCAL"],
        "dp": raw["NOME_DELEGACIA_CIRCUNSCRICAO"],
        "cmd": raw["CMD"], "btl": raw["BTL"], "cia": raw["CIA"],
        "municipio": raw["NOME_MUNICIPIO_CIRCUNSCRICAO"],
    })
    df = df.drop_duplicates(["bo", "natureza"])
    rep["pares_bo_natureza"] = len(df)
    rep["bos_distintos"] = int(df["bo"].nunique())

    ok = (df["lat"].between(-90, 90) & df["lon"].between(-180, 180)).fillna(False)
    sp = df["municipio"] == config.MUNICIPALITY
    rep["bos_capital_circunscricao"] = int(df.loc[sp, "bo"].nunique())
    rep["bos_capital_sem_coordenada"] = int(df.loc[sp & ~ok, "bo"].nunique())
    rep["bos_capital_sem_coordenada_por_natureza"] = (
        df[sp & ~ok].drop_duplicates("bo")["natureza"].value_counts().head(10).to_dict())
    df = df[ok].copy()
    df["h3"] = [h3.latlng_to_cell(a, b, H3_RES) for a, b in zip(df["lat"], df["lon"])]
    inside = df["h3"].isin(grid_cells)
    rep["bos_capital_coord_fora_da_malha"] = int(df.loc[~inside & sp[ok], "bo"].nunique())
    df = df[inside].copy()
    rep["bos_na_malha"] = int(df["bo"].nunique())

    df["peso_natureza"] = df["natureza"].map(config.SEVERITY_WEIGHTS)
    rep["naturezas_sem_peso"] = sorted(
        df.loc[df["peso_natureza"].isna(), "natureza"].dropna().unique().tolist())
    df["peso_natureza"] = df["peso_natureza"].fillna(config.DEFAULT_SEVERITY)

    band = _band_from_hour(df["hora"])
    band = band.fillna(df["periodo"].map(PERIODO_TO_BAND).astype("string"))
    df["faixa"] = band.fillna("incerta")
    rep["bos_por_faixa"] = df.drop_duplicates("bo")["faixa"].value_counts().to_dict()
    return df, rep


def _mode(s: pd.Series) -> pd.Series:
    return s.dropna().groupby(level=0).agg(lambda x: x.mode().iat[0] if len(x) else pd.NA)


def smooth(cells: list[str], values: np.ndarray, alpha: float = SMOOTH_ALPHA) -> np.ndarray:
    val = dict(zip(cells, values))
    out = np.empty(len(values), dtype=float)
    for i, c in enumerate(cells):
        nb = [val[x] for x in h3.grid_disk(c, 1) if x != c and x in val]
        out[i] = alpha * values[i] + (1 - alpha) * (np.mean(nb) if nb else values[i])
    return out


def aggregate(df: pd.DataFrame, grid: gpd.GeoDataFrame) -> gpd.GeoDataFrame:
    cells = grid["h3"].tolist()
    out = grid[["h3", "area_km2", "geometry"]].copy().set_index("h3")
    lat_lon = [h3.cell_to_latlng(c) for c in cells]
    out["lat"] = [p[0] for p in lat_lon]
    out["lon"] = [p[1] for p in lat_lon]

    bos = (df.sort_values("peso_natureza", ascending=False)
             .drop_duplicates("bo").set_index("h3"))
    out["n_ocorrencias"] = bos.groupby(level=0).size()
    out["peso_severidade"] = bos.groupby(level=0)["peso_natureza"].sum()
    out["n_favela"] = bos["tipolocal"].isin(config.FAVELA_TIPOLOCAIS).groupby(level=0).sum()
    for band in [*TIME_BANDS, "incerta"]:
        b = bos[bos["faixa"] == band]
        out[f"n_{band}"] = b.groupby(level=0).size()
        if band != "incerta":
            out[f"peso_{band}"] = b.groupby(level=0)["peso_natureza"].sum()

    nat = df.groupby(["h3", "natureza"]).size().unstack(fill_value=0)
    nat.columns = ["nat_" + c for c in nat.columns]
    out = out.join(nat)

    out = out.fillna({c: 0 for c in out.columns if c.startswith(("n_", "peso_", "nat_"))})
    for c in out.columns:
        if c.startswith(("n_", "nat_")):
            out[c] = out[c].astype(int)
    out["densidade_km2"] = out["n_ocorrencias"] / out["area_km2"]

    for key, col in [("total", "peso_severidade")] + [(b, f"peso_{b}") for b in TIME_BANDS]:
        s = smooth(cells, out.loc[cells, col].to_numpy(float))
        out[f"w_{key}"] = s / s.sum() if s.sum() > 0 else 0.0

    out["w_percentil"] = out["w_total"].rank(pct=True) * 100
    out["perigosa"] = out["w_percentil"] >= DANGER_PCTL

    for col in ["cmd", "btl", "cia", "dp"]:
        out[f"{col}_predominante"] = _mode(bos[col]).reindex(out.index)

    out = out.reset_index()
    return gpd.GeoDataFrame(out, geometry="geometry", crs=grid.crs)


def _cover_frac(g: gpd.GeoDataFrame, layers: list[Path]) -> pd.Series:
    polys = pd.concat([gpd.read_file(p).to_crs(CRS_M)[["geometry"]] for p in layers])
    union = gpd.GeoDataFrame(geometry=[polys.geometry.make_valid().union_all()], crs=CRS_M)
    inter = gpd.overlay(g, union, how="intersection", keep_geom_type=True)
    area = inter.set_index("h3").area.groupby(level=0).sum()
    return (area.reindex(g["h3"]).fillna(0).to_numpy() / g.area.to_numpy()).clip(0, 1)


def _population(g: gpd.GeoDataFrame, rep: dict) -> pd.Series:
    pop = pd.read_csv(IBGE_CSV, sep=";", encoding="latin-1", usecols=["CD_SETOR", "CD_MUN", "v0001"],
                      dtype={"CD_SETOR": str, "CD_MUN": str})
    pop = pop[pop["CD_MUN"] == str(config.IBGE_SP_CAPITAL)]
    pop["v0001"] = pd.to_numeric(pop["v0001"], errors="coerce").fillna(0)
    st = gpd.read_file(GEOSAMPA / "setor_censitario_2022.geojson").to_crs(CRS_M)
    st = st.merge(pop, left_on="cd_original_setor_censitario", right_on="CD_SETOR", how="left")
    rep["pop_censo2022_ibge"] = int(pop["v0001"].sum())
    rep["setores_sem_populacao"] = int(st["v0001"].isna().sum())
    st["v0001"] = st["v0001"].fillna(0)
    st["a_tot"] = st.area
    inter = gpd.overlay(g, st[["v0001", "a_tot", "geometry"]], how="intersection",
                        keep_geom_type=True)
    inter["p"] = inter["v0001"] * inter.area / inter["a_tot"]
    p = inter.groupby("h3")["p"].sum().reindex(g["h3"]).fillna(0)
    rep["pop_censo2022_na_malha"] = round(float(p.sum()))
    rep["pop_alvo"] = POP_TARGET
    return p


def _by_centroid(hexes: gpd.GeoDataFrame, path: Path, cols: dict[str, str]) -> pd.DataFrame:
    pts = gpd.GeoDataFrame(hexes[["h3"]], geometry=gpd.points_from_xy(hexes.lon, hexes.lat),
                           crs="EPSG:4326")
    lay = gpd.read_file(path)[[*cols, "geometry"]].rename(columns=cols)
    j = gpd.sjoin(pts, lay, how="left", predicate="within").drop_duplicates("h3")
    return j.set_index("h3")[list(cols.values())].reindex(hexes["h3"]).reset_index(drop=True)


def add_context(hexes: gpd.GeoDataFrame, rep: dict) -> gpd.GeoDataFrame:
    needed = [IBGE_CSV, *(GEOSAMPA / f"{n}.geojson" for n in (
        "setor_censitario_2022", "massa_d_agua", "represa_nivel_maximo",
        "GEOSAMPA_cadparcs_parque_unidade_conservacao", "distrito_municipal",
        "batalhao_policia_militar", "companhia_policia_militar"))]
    missing = [str(p) for p in needed if not p.exists()]
    if missing:
        log.warning("contexto (população/água/parques/limites) omitido; faltam: %s", missing)
        return hexes
    g = hexes[["h3", "geometry"]].to_crs(CRS_M)

    pop = _population(g, rep).to_numpy()
    hexes["pop_censo2022"] = pop.round(1)
    hexes["populacao"] = (pop * POP_TARGET / pop.sum()).round(1)
    hexes["pop_densidade_km2"] = (hexes["populacao"] / hexes["area_km2"]).round(1)
    hexes["ocorrencias_por_mil_hab"] = (
        1000 * hexes["n_ocorrencias"] / hexes["populacao"].where(hexes["populacao"] >= 50)).round(2)

    hexes["frac_agua"] = _cover_frac(g, [GEOSAMPA / "massa_d_agua.geojson",
                                         GEOSAMPA / "represa_nivel_maximo.geojson"]).round(3)
    hexes["frac_parque"] = _cover_frac(
        g, [GEOSAMPA / "GEOSAMPA_cadparcs_parque_unidade_conservacao.geojson"]).round(3)
    hexes["pode_posicionar"] = ((hexes["frac_agua"] + hexes["frac_parque"]) < BLOCK_FRAC) | (
        hexes["populacao"] >= URBAN_MIN_POP)

    for name, cols in [
        ("distrito_municipal", {"nm_distrito_municipal": "distrito", "nm_regiao_05": "zona"}),
        ("batalhao_policia_militar", {"nm_batalhao_policia_militar": "batalhao_geosampa"}),
        ("companhia_policia_militar", {"nm_companhia_policia_militar": "companhia_geosampa"}),
    ]:
        part = _by_centroid(hexes, GEOSAMPA / f"{name}.geojson", cols)
        for c in part.columns:
            hexes[c] = part[c].to_numpy()

    pop_n = hexes["populacao"] / hexes["populacao"].sum()
    for key in ["total", *TIME_BANDS]:
        hexes[f"wz_{key}"] = W_POP * pop_n + W_CRIME * hexes[f"w_{key}"]

    rep["celulas_bloqueadas"] = int((~hexes["pode_posicionar"]).sum())
    rep["populacao_por_zona"] = hexes.groupby("zona")["populacao"].sum().round().to_dict()
    return hexes


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--xlsx", type=Path, default=Path("data/raw/SPDadosCriminais_2026.xlsx"))
    ap.add_argument("--grid", type=Path, default=Path("data/raw/malha_hex_sp_h3r8.geojson"))
    ap.add_argument("--out", type=Path, default=Path("data/processed/hex_r8"))
    a = ap.parse_args(argv)
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s")

    grid = gpd.read_file(a.grid)
    raw = read_xlsx(a.xlsx, Path("data/raw") / f"{a.xlsx.stem}.full.parquet")
    df, rep = prepare(raw, set(grid["h3"]))
    hexes = add_context(aggregate(df, grid), rep)
    rep["celulas"] = len(hexes)
    rep["celulas_sem_ocorrencia"] = int((hexes["n_ocorrencias"] == 0).sum())
    rep["celulas_perigosas"] = int(hexes["perigosa"].sum())
    rep["parametros"] = {"h3_res": H3_RES, "suavizacao_alpha": SMOOTH_ALPHA,
                         "perigosa_percentil": DANGER_PCTL, "faixas": TIME_BANDS,
                         "populacao_alvo": POP_TARGET, "bloqueio_frac": BLOCK_FRAC,
                         "bloqueio_isenta_pop_min": URBAN_MIN_POP,
                         "wz_pesos": {"populacao": W_POP, "crime": W_CRIME},
                         "modelo": PARAMS,
                         "pesos_severidade": config.SEVERITY_WEIGHTS,
                         "peso_padrao": config.DEFAULT_SEVERITY}

    a.out.mkdir(parents=True, exist_ok=True)
    hexes.to_file(a.out / "hex_sp_r8_crimes.geojson", driver="GeoJSON")
    hexes.to_parquet(a.out / "hex_sp_r8_crimes.parquet", index=False)
    hexes.drop(columns="geometry").to_csv(a.out / "hex_sp_r8_crimes.csv", index=False)
    (a.out / "relatorio.json").write_text(json.dumps(rep, ensure_ascii=False, indent=2))
    log.info("relatório: %s", json.dumps({k: v for k, v in rep.items() if k != "parametros"},
                                          ensure_ascii=False))


if __name__ == "__main__":
    main()

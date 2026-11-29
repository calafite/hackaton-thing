"""Build an interactive Crime vs Police Activity map for Rio de Janeiro from
ISP-RJ open data (ispdados.rj.gov.br, the public data behind ISPGeo).

Downloads are cached under data/raw/isp_rj/. Outputs:
- data/processed/isp_cisp.geojson   CISP polygons + 12-month metrics
- data/processed/isp_upp.geojson    UPP (pacification unit) boundaries
- data/processed/isp_centroids.geojson  CISP centroids + officers-killed metric
- maps/isp-crime-police.html        self-contained MapLibre GL map (compressed topological payload)

Metrics aggregate the last 12 months at ISP consolidation phase 3 (definitive);
phase-2 rows are still under review. Missing indicator cells are treated as 0
(ISP convention: null = not reported, not an observed zero).
"""

from __future__ import annotations

import argparse
import base64
import gzip
import json
import logging
import math
from collections import defaultdict
from pathlib import Path
from typing import Any
from urllib.request import urlretrieve

import pandas as pd

log = logging.getLogger(__name__)

COORD_SCALE = 100_000
B64_WRAP = 160

BASE = "https://www.ispdados.rj.gov.br/Arquivos/"
RAW = Path("data/raw/isp_rj")
OUT_GEO = Path("data/processed")
OUT_MAP = Path("maps/isp-crime-police.html")

FILES = {
    "stats": "BaseDPEvolucaoMensalCisp.csv",
    "arms": "ArmasApreendidasEvolucaoCisp.csv",
    "relacao": "Relacao_RISPxAISPxCISP.csv",
    "cisp_shp": "CISPshp.rar",
    "upp_shp": "UPPshp.rar",
}

# CISP-month indicators aggregated into the two headline indices.
CRIME_COLS = ["letalidade_violenta", "total_roubos", "total_furtos"]
ACTIVITY_COLS = ["apf", "aaapai", "apreensao_drogas", "recuperacao_veiculos"]
CONTEXT_COLS = [
    "registro_ocorrencias",
    "hom_por_interv_policial",
    "pol_militares_mortos_serv",
    "pol_civis_mortos_serv",
]


def fetch(name: str) -> Path:
    path = RAW / name
    if not path.exists():
        log.info("downloading %s", name)
        urlretrieve(BASE + name, path)
    return path


def extract(rar: Path, dest: Path) -> None:
    if dest.exists():
        return
    import subprocess

    dest.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["unar", "-q", "-o", str(dest.parent), str(rar)], check=True)


def load_stats(path: Path) -> pd.DataFrame:
    df = pd.read_csv(path, sep=";", encoding="latin-1")
    latest_consolidated = sorted(df.loc[df.fase == 3, "mes_ano"].unique())[-12:]
    window = df[df.mes_ano.isin(latest_consolidated)]
    provisional = df[df.mes_ano > latest_consolidated[-1]].mes_ano.nunique()
    log.info(
        "window: %s..%s (%d consolidated months; %d provisional months skipped)",
        latest_consolidated[0],
        latest_consolidated[-1],
        len(latest_consolidated),
        provisional,
    )
    cols = CRIME_COLS + ACTIVITY_COLS + CONTEXT_COLS
    agg = window.groupby("cisp")[cols].sum(min_count=1).fillna(0.0)
    meta = window.groupby("cisp")[["munic", "regiao", "aisp", "risp"]].last()
    return agg.join(meta), latest_consolidated


def load_arms(path: Path, window: list[str]) -> pd.Series:
    df = pd.read_csv(path, sep=";", encoding="latin-1")
    period = (
        df["ano"].astype("Int64").astype(str)
        + "m"
        + df["mes"].astype("Int64").astype(str).str.zfill(2)
    )
    return df.loc[period.isin(window)].groupby("cisp")["arma_fogo_total"].sum()


def load_names(path: Path) -> pd.DataFrame:
    rel = pd.read_csv(path, sep=";", encoding="utf-8-sig")
    rel.columns = [c.strip().lower() for c in rel.columns]
    rel = rel.rename(
        columns={
            "unidade territorial": "territory",
            "município": "municipio",
            "região de governo": "gov_region",
        }
    )
    # Several CISPs have multiple territorial-unit rows over time — collapse
    # to the most recent definition so the merge stays one-to-one.
    dupes = rel["cisp"].duplicated().sum()
    if dupes:
        log.info("relacao: collapsing %d duplicate CISP rows to latest", dupes)
        rel = rel.groupby("cisp", as_index=False).last()
    return rel.set_index("cisp")[["territory", "municipio", "gov_region"]]


def percentile_gap(crime: pd.Series, activity: pd.Series) -> pd.Series:
    """Rank-percentile difference crime vs activity, in [-1, 1].

    >0 means the area's crime rank outranks its police-activity rank —
    the 'under-policed' signature this map exists to surface.
    """
    return crime.rank(pct=True) - activity.rank(pct=True)


def build_geojson() -> tuple[dict, dict, dict, list[str]]:
    import geopandas as gpd

    for name in FILES.values():
        fetch(name)
    extract(RAW / FILES["cisp_shp"], RAW / "cisp_shp")
    extract(RAW / FILES["upp_shp"], RAW / "upp_shp")

    stats, window = load_stats(RAW / FILES["stats"])
    stats["arma_fogo_total"] = load_arms(RAW / FILES["arms"], window)
    names = load_names(RAW / FILES["relacao"])

    stats["crime_total"] = stats[CRIME_COLS].sum(axis=1)
    stats["activity_total"] = stats[ACTIVITY_COLS].sum(axis=1)
    stats["policiais_mortos"] = stats["pol_militares_mortos_serv"] + stats["pol_civis_mortos_serv"]
    stats["policing_gap"] = percentile_gap(stats["crime_total"], stats["activity_total"])

    cisp = gpd.read_file(RAW / "cisp_shp/CISPshp/CISP.shp")
    cisp["cisp"] = cisp["CISP"].astype(int)
    geo = cisp.merge(stats, left_on="cisp", right_index=True, how="left").merge(
        names, left_on="cisp", right_index=True, how="left"
    )
    unjoined = geo["crime_total"].isna().sum()
    if unjoined:
        log.warning("%d CISP polygons have no matching stats rows", unjoined)
    for col in ["crime_total", "activity_total", "policing_gap"]:
        geo[col] = geo[col].fillna(0.0)
    geo["crime_km2"] = geo["crime_total"] / geo["areakm2"].clip(lower=1e-6)
    geo["activity_km2"] = geo["activity_total"] / geo["areakm2"].clip(lower=1e-6)

    props = (
        [
            "cisp",
            "aisp",
            "risp",
            "territory",
            "munic",
            "regiao",
            "municipio",
            "gov_region",
            "areakm2",
        ]
        + CRIME_COLS
        + ACTIVITY_COLS
        + CONTEXT_COLS
        + [
            "arma_fogo_total",
            "crime_total",
            "activity_total",
            "policiais_mortos",
            "policing_gap",
            "crime_km2",
            "activity_km2",
        ]
    )
    geo = geo[props + ["geometry"]].copy()
    for c in geo.select_dtypes("number").columns:
        geo[c] = geo[c].round(3)
    geo["geometry"] = geo.geometry.simplify(0.0003, preserve_topology=True)

    upp = gpd.read_file(RAW / "upp_shp/SHP/UPP_LIMITES.shp").rename(
        columns={"NOME UPP": "name", "NOME UPP 2": "name_alt"}
    )
    upp["geometry"] = upp.geometry.simplify(0.0003, preserve_topology=True)

    centroids = geo.copy()
    centroids["geometry"] = geo.geometry.to_crs("EPSG:3857").centroid.to_crs("EPSG:4326")

    out = (
        json.loads(geo.to_json()),
        json.loads(upp.to_json()),
        json.loads(centroids.to_json()),
        window,
    )
    log.info(
        "cisp=%d upp=%d joined=%d",
        len(geo),
        len(upp),
        int(geo["crime_total"].notna().sum()),
    )
    return out


def _quantize_ring(ring: list[list[float]]) -> list[tuple[int, int]]:
    q = [(round(x * COORD_SCALE), round(y * COORD_SCALE)) for x, y in ring]
    if not q:
        return q
    if q[0] != q[-1]:
        q.append(q[0])
    dedup = [q[0]]
    for pt in q[1:]:
        if pt != dedup[-1]:
            dedup.append(pt)
    if len(dedup) >= 2 and dedup[0] != dedup[-1]:
        dedup.append(dedup[0])
    # Keep raw quantized ring for sub-meter slivers so every LinearRing stays >= 4 vertices.
    return q if len(dedup) < 4 else dedup


def _iter_fc_rings(fc: dict) -> list[list[tuple[int, int]]]:
    rings: list[list[tuple[int, int]]] = []
    for feat in fc["features"]:
        geom = feat["geometry"]
        polys = [geom["coordinates"]] if geom["type"] == "Polygon" else geom["coordinates"]
        for poly in polys:
            for ring in poly:
                rings.append(_quantize_ring(ring))
    return rings


def _delta_encode_arc(pts: list[tuple[int, int]]) -> list[int]:
    out: list[int] = []
    px = py = 0
    for x, y in pts:
        out.append(x - px)
        out.append(y - py)
        px, py = x, y
    return out


def _encode_topology(fcs: list[dict]) -> tuple[list[list[int]], list[list]]:
    neighbors: dict[tuple[int, int], set[tuple[int, int]]] = defaultdict(set)
    for pts in [r for fc in fcs for r in _iter_fc_rings(fc)]:
        n = len(pts) - 1
        for i in range(n):
            neighbors[pts[i]].add(pts[(i + 1) % n])
            neighbors[pts[i]].add(pts[(i - 1) % n])
    junctions = {pt for pt, nbrs in neighbors.items() if len(nbrs) != 2}

    arcs: list[list[tuple[int, int]]] = []
    arc_map: dict[tuple[tuple[int, int], ...], int] = {}

    def intern_arc(seg: list[tuple[int, int]]) -> int:
        fwd = tuple(seg)
        if fwd in arc_map:
            return arc_map[fwd]
        rev = tuple(reversed(seg))
        if rev in arc_map:
            return ~arc_map[rev]
        idx = len(arcs)
        arcs.append(seg)
        arc_map[fwd] = idx
        return idx

    def encode_ring(ring: list[list[float]]) -> list[int]:
        pts = _quantize_ring(ring)
        n = len(pts) - 1
        j_idx = [i for i in range(n) if pts[i] in junctions]
        if not j_idx:
            # Canonical min-vertex rotation so identical isolated loops deduplicate.
            ring_pts = pts[:-1]
            min_pt = min(ring_pts)
            best = min(ring_pts[i:] + ring_pts[:i] for i, p in enumerate(ring_pts) if p == min_pt)
            return [intern_arc(best + [best[0]])]
        j0 = j_idx[0]
        rot = pts[j0:n] + pts[:j0] + [pts[j0]]
        rot_j = [i for i in range(1, n) if rot[i] in junctions] + [n]
        refs: list[int] = []
        start = 0
        for end in rot_j:
            refs.append(intern_arc(rot[start : end + 1]))
            start = end
        return refs

    encoded_geoms: list[list] = []
    for fc in fcs:
        layer_geoms: list[list] = []
        for feat in fc["features"]:
            geom = feat["geometry"]
            if geom["type"] == "Polygon":
                layer_geoms.append([0, [[encode_ring(r) for r in geom["coordinates"]]]])
            elif geom["type"] == "MultiPolygon":
                layer_geoms.append(
                    [1, [[encode_ring(r) for r in poly] for poly in geom["coordinates"]]]
                )
            else:
                raise ValueError(f"Unsupported geometry type: {geom['type']}")
        encoded_geoms.append(layer_geoms)

    return [_delta_encode_arc(a) for a in arcs], encoded_geoms


def _clean_val(val: Any) -> Any:
    if isinstance(val, float):
        if not math.isfinite(val):
            return None
        if val.is_integer():
            return int(val)
    return val


def _encode_table(features: list[dict]) -> dict[str, list]:
    cols = list(dict.fromkeys(k for feat in features for k in feat.get("properties", {})))
    rows = [[_clean_val(feat.get("properties", {}).get(c)) for c in cols] for feat in features]
    return {"cols": cols, "rows": rows}


def encode_map_payload(cisp: dict, upp: dict, centroids: dict, window: list[str]) -> str:
    """Encode GeoJSON layers into a wrapped base64(gzip) topological+columnar payload."""
    arcs, (cisp_geoms, upp_geoms) = _encode_topology([cisp, upp])
    cent = [
        [
            round(coords[0] * COORD_SCALE),
            round(coords[1] * COORD_SCALE),
            _clean_val(feat.get("properties", {}).get("policiais_mortos", 0)),
        ]
        for feat in centroids["features"]
        for coords in [feat["geometry"]["coordinates"]]
    ]
    payload = {
        "scale": COORD_SCALE,
        "window": window,
        "arcs": arcs,
        "cisp": {"tbl": _encode_table(cisp["features"]), "geoms": cisp_geoms},
        "upp": {"tbl": _encode_table(upp["features"]), "geoms": upp_geoms},
        "cent": cent,
    }
    raw = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    gz = gzip.compress(raw, compresslevel=9, mtime=0)
    b64 = base64.b64encode(gz).decode("ascii")
    return "\n".join(b64[i : i + B64_WRAP] for i in range(0, len(b64), B64_WRAP))


MAP_CSS_JS = r"""<!DOCTYPE html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<title>RJ — Crime vs Police Activity (ISP-RJ)</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<link href="https://unpkg.com/maplibre-gl@4.7.1/dist/maplibre-gl.css" rel="stylesheet">
<style>
  html, body { margin:0; height:100%; font-family: 'Segoe UI', system-ui, sans-serif; }
  #map { position:absolute; inset:0; }
  .panel { position:absolute; top:12px; left:12px; z-index:10; width:290px;
    background:rgba(15,17,22,.92); color:#e8eaf0; border-radius:10px; padding:14px 16px;
    box-shadow:0 4px 18px rgba(0,0,0,.5); font-size:13px; }
  .panel h1 { font-size:15px; margin:0 0 8px; letter-spacing:.4px; }
  .panel label { display:block; margin:8px 0 3px; color:#9aa3b2; font-size:11px;
    text-transform:uppercase; letter-spacing:.6px; }
  .panel select, .panel button { width:100%; padding:6px; border-radius:6px;
    border:1px solid #3a4150; background:#1d212b; color:#e8eaf0; font-size:13px; }
  .seg { display:flex; gap:4px; }
  .seg button { flex:1; cursor:pointer; }
  .seg button.on { background:#2f6fed; border-color:#2f6fed; }
  .chk { display:flex; align-items:center; gap:8px; margin-top:8px; }
  .chk input { accent-color:#2f6fed; }
  #legend { margin-top:10px; }
  .sw { display:inline-block; width:14px; height:10px; border-radius:2px; margin-right:6px; }
  .lrow { display:flex; align-items:center; font-size:11px; color:#c8cdd8; margin:2px 0; }
  #note { margin-top:10px; font-size:10.5px; color:#7c8698; line-height:1.45; }
  .maplibregl-popup-content { max-width:320px; font-size:12px; }
  .maplibregl-popup-content h3 { margin:0 0 6px; font-size:13px; }
  .maplibregl-popup-content table { border-collapse:collapse; width:100%; }
  .maplibregl-popup-content td { padding:1.5px 4px; }
  .maplibregl-popup-content td:last-child { text-align:right; font-variant-numeric:tabular-nums; }
</style>
</head>
<body>
<div id="map"></div>
<div class="panel">
  <h1>Crime vs Police Activity — RJ</h1>
  <label>Layer</label>
  <div class="seg">
    <button id="m-crime" class="on">Crime</button>
    <button id="m-act">Police</button>
    <button id="m-gap">Gap</button>
  </div>
  <label id="metric-label">Crime metric</label>
  <select id="metric"></select>
  <div class="chk"><input type="checkbox" id="perkm2"><span>per km² (density)</span></div>
  <div class="chk"><input type="checkbox" id="upp" checked><span>UPP pacification areas</span></div>
  <div class="chk">
    <input type="checkbox" id="deaths" checked><span>Officers killed in service</span>
  </div>
  <div id="legend"></div>
  <div id="note">Loading map data…</div>
</div>
<script id="isp-data" type="application/gzip+base64">
__ISP_DATA__
</script>
<script src="https://unpkg.com/maplibre-gl@4.7.1/dist/maplibre-gl.js"></script>
<script>
let CISP = null, UPP = null, CENTROIDS = null, WINDOW = [];
let ready = false;

const CRIME_METRICS = {
  crime_total: 'Crime index (lethal violence + robberies + thefts)',
  letalidade_violenta: 'Violent lethality',
  total_roubos: 'Robberies',
  total_furtos: 'Thefts',
  registro_ocorrencias: 'All occurrence reports',
};
const ACT_METRICS = {
  activity_total: 'Activity index (arrests + drug ops + recoveries)',
  apf: 'Flagrante arrests (APF)',
  apreensao_drogas: 'Drug seizure operations',
  arma_fogo_total: 'Firearms seized',
  hom_por_interv_policial: 'Deaths by police intervention',
  recuperacao_veiculos: 'Vehicles recovered',
};
const LABELS = {
  crime_total:'Crime index', letalidade_violenta:'Violent lethality', total_roubos:'Robberies',
  total_furtos:'Thefts', registro_ocorrencias:'All reports', activity_total:'Activity index',
  apf:'Flagrante arrests', aaapai:'Juvenile apprehensions', apreensao_drogas:'Drug seizure ops',
  arma_fogo_total:'Firearms seized', hom_por_interv_policial:'Deaths by police',
  recuperacao_veiculos:'Vehicles recovered', policiais_mortos:'Officers killed',
  policing_gap:'Policing gap', crime_km2:'Crime/km²', activity_km2:'Activity/km²',
};
const ORDER = [
  'crime_total','letalidade_violenta','total_roubos','total_furtos','registro_ocorrencias',
  'activity_total','apf','aaapai','apreensao_drogas','arma_fogo_total','hom_por_interv_policial',
  'recuperacao_veiculos','policiais_mortos','policing_gap',
];

async function decodePayload() {
  const el = document.getElementById('isp-data');
  const b64 = el.textContent.replace(/\s+/g, '');
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
  const data = await new Response(stream).json();
  const scale = data.scale;
  const arcs = data.arcs.map(arr => {
    const pts = [];
    let x = 0, y = 0;
    for (let i = 0; i < arr.length; i += 2) {
      x += arr[i];
      y += arr[i + 1];
      pts.push([x / scale, y / scale]);
    }
    return pts;
  });
  const buildRing = refs => {
    const ring = [];
    for (const ref of refs) {
      const pts = ref >= 0 ? arcs[ref] : arcs[~ref].slice().reverse();
      if (!ring.length) ring.push(...pts);
      else ring.push(...pts.slice(1));
    }
    return ring;
  };
  const buildLayer = layer => ({
    type: 'FeatureCollection',
    features: layer.geoms.map(([t, polys], idx) => {
      const props = {};
      const row = layer.tbl.rows[idx];
      layer.tbl.cols.forEach((c, j) => { props[c] = row[j]; });
      const coords = polys.map(poly => poly.map(buildRing));
      return {
        type: 'Feature',
        properties: props,
        geometry: {
          type: t === 0 ? 'Polygon' : 'MultiPolygon',
          coordinates: t === 0 ? coords[0] : coords,
        },
      };
    }),
  });
  return {
    cisp: buildLayer(data.cisp),
    upp: buildLayer(data.upp),
    centroids: {
      type: 'FeatureCollection',
      features: data.cent.map(([x, y, deaths]) => ({
        type: 'Feature',
        properties: { policiais_mortos: deaths },
        geometry: { type: 'Point', coordinates: [x / scale, y / scale] },
      })),
    },
    window: data.window,
  };
}

const map = new maplibregl.Map({
  container: 'map',
  style: {
    version: 8,
    sources: { base: { type:'raster',
      tiles:['https://a.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png',
             'https://b.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png',
             'https://c.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png'],
      tileSize:256, attribution:'© OpenStreetMap contributors © CARTO · data: ISP-RJ' } },
    layers: [{ id:'base', type:'raster', source:'base' }]
  },
  center: [-43.42, -22.95], zoom: 9.4
});
map.addControl(new maplibregl.NavigationControl());

let mode = 'crime', metric = 'crime_total', perKm2 = false;

function quantiles(vals, n) {
  const s = vals.filter(v => v > 0).sort((a,b)=>a-b);
  if (!s.length) return [1,2,3,4];
  return Array.from({length:n}, (_,i)=>s[Math.min(s.length-1, Math.floor((i+1)*s.length/n))]);
}

function ramp() {
  if (mode === 'gap') {
    return { expr: ['interpolate',['linear'],['get','policing_gap'],
      -0.8,'#2166ac', -0.3,'#92c5de', 0,'#2a2f3a', 0.3,'#f4a582', 0.8,'#b2182b'],
      prop: 'policing_gap' };
  }
  const vals = CISP.features.map(f => {
    const p = f.properties;
    const v = p[metric] || 0;
    return perKm2 ? v / Math.max(p.areakm2 || 0, 1e-6) : v;
  });
  const breaks = quantiles(vals, 4);
  const colors = mode === 'crime'
    ? ['#2a2f3a','#7a3b8f','#c0392b','#f39c12','#f7dc6f']
    : ['#2a2f3a','#1a5276','#1e8449','#52be80','#d4ef9e'];
  const valExpr = perKm2
    ? ['/', ['coalesce', ['get', metric], 0], ['max', ['coalesce', ['get', 'areakm2'], 0], 1e-6]]
    : ['coalesce', ['get', metric], 0];
  const expr = ['step', valExpr, colors[0]];
  breaks.forEach((b,i)=>expr.push(b, colors[i+1]));
  return {expr, breaks, colors, prop: metric};
}

function refresh() {
  if (!ready) return;
  const r = ramp();
  map.setPaintProperty('cisp-fill','fill-color', r.expr);
  map.setPaintProperty('cisp-fill','fill-opacity', mode==='gap'?0.85:0.7);
  const lg = document.getElementById('legend');
  if (mode === 'gap') {
    lg.innerHTML =
      '<div class="lrow"><span class="sw" style="background:#b2182b"></span>'
      + 'crime ≫ activity (under-policed)</div>'
      + '<div class="lrow"><span class="sw" style="background:#2166ac"></span>'
      + 'activity ≫ crime</div>';
    return;
  }
  const title = `${LABELS[r.prop]||r.prop}${perKm2 ? ' / km²' : ''}`;
  let html = `<div class="lrow" style="margin-bottom:4px"><b>${title}</b></div>`
    + `<div class="lrow"><span class="sw" style="background:${r.colors[0]}"></span>0 / low</div>`;
  r.breaks.forEach((b,i)=>{
    html += `<div class="lrow"><span class="sw" style="background:${r.colors[i+1]}"></span>`
      + `≥ ${fmt(b)}</div>`;
  });
  lg.innerHTML = html;
}
function fmt(v){ return v>=1000 ? (v/1000).toFixed(1)+'k' : Math.round(v*10)/10; }

Promise.all([decodePayload(), new Promise(resolve => map.on('load', resolve))])
  .then(([decoded]) => {
    CISP = decoded.cisp;
    UPP = decoded.upp;
    CENTROIDS = decoded.centroids;
    WINDOW = decoded.window;
    map.addSource('cisp', {type:'geojson', data:CISP});
    map.addSource('upp', {type:'geojson', data:UPP});
    map.addSource('centroids', {type:'geojson', data:CENTROIDS});
    map.addLayer({id:'cisp-fill', type:'fill', source:'cisp',
      paint:{'fill-color':'#2a2f3a','fill-opacity':0.7}});
    map.addLayer({id:'cisp-line', type:'line', source:'cisp',
      paint:{'line-color':'#0b0d11','line-width':0.8,'line-opacity':0.9}});
    map.addLayer({id:'upp-fill', type:'fill', source:'upp',
      paint:{'fill-color':'#f1c40f','fill-opacity':0.12}});
    map.addLayer({id:'upp-line', type:'line', source:'upp',
      paint:{'line-color':'#f1c40f','line-width':1.6,'line-dasharray':[3,2]}});
    map.addLayer({id:'deaths', type:'circle', source:'centroids',
      paint:{
        'circle-radius':['interpolate',['linear'],['get','policiais_mortos'],0,0,1,4,10,10,30,16],
        'circle-color':'#e74c3c','circle-opacity':0.85,
        'circle-stroke-color':'#fff','circle-stroke-width':1}});
    const uppVis = document.getElementById('upp').checked ? 'visible' : 'none';
    ['upp-fill','upp-line'].forEach(l=>map.setLayoutProperty(l,'visibility',uppVis));
    const deathsVis = document.getElementById('deaths').checked ? 'visible' : 'none';
    map.setLayoutProperty('deaths','visibility',deathsVis);
    document.getElementById('note').innerHTML =
      `Source: ISP-RJ open data (ispdados.rj.gov.br), last 12 consolidated months
       <b>${WINDOW[0]} – ${WINDOW[WINDOW.length-1]}</b>. Registro de Ocorrência titles;
       one record may carry several titles. Gap layer: rank-percentile difference
       (crime vs police activity) per CISP area.`;
    ready = true;
    populate();
  })
  .catch(err => {
    console.error('Failed to decode ISP map payload:', err);
    document.getElementById('note').textContent =
      `Error decoding map data: ${err && err.message ? err.message : String(err)}`;
  });

function populate() {
  const sel = document.getElementById('metric');
  const src = mode==='act' ? ACT_METRICS : CRIME_METRICS;
  sel.innerHTML = Object.entries(src)
    .map(([k,v])=>`<option value="${k}">${v}</option>`).join('');
  sel.value = metric in src ? metric : Object.keys(src)[0];
  metric = sel.value;
  document.getElementById('metric-label').textContent =
    mode==='act' ? 'Police activity metric' : 'Crime metric';
  document.getElementById('metric').disabled = mode==='gap';
  document.getElementById('perkm2').disabled = mode==='gap';
  refresh();
}

['crime','act','gap'].forEach(m => document.getElementById('m-'+m).onclick = e => {
  mode = m;
  document.querySelectorAll('.seg button').forEach(b=>b.classList.remove('on'));
  e.target.classList.add('on');
  populate();
});
document.getElementById('metric').onchange = e => { metric = e.target.value; refresh(); };
document.getElementById('perkm2').onchange = e => { perKm2 = e.target.checked; refresh(); };
document.getElementById('upp').onchange = e => {
  if (!ready) return;
  const vis = e.target.checked ? 'visible' : 'none';
  ['upp-fill','upp-line'].forEach(l=>map.setLayoutProperty(l,'visibility',vis));
};
document.getElementById('deaths').onchange = e => {
  if (!ready) return;
  map.setLayoutProperty('deaths','visibility',e.target.checked?'visible':'none');
};

map.on('click','cisp-fill', e => {
  const p = e.features[0].properties;
  const rows = ORDER.filter(k=>p[k]!==undefined && p[k]!==null)
    .map(k=>`<tr><td>${LABELS[k]||k}</td><td><b>${fmt(p[k])}</b></td></tr>`).join('');
  const sub = `${p.munic||p.municipio||''} · AISP ${p.aisp} · ${(p.areakm2??0).toFixed(1)} km²`;
  new maplibregl.Popup()
    .setLngLat(e.lngLat)
    .setHTML(`<h3>CISP ${p.cisp} — ${p.territory||'n/a'}</h3>
      <div style="color:#666;margin-bottom:6px">${sub}</div>
      <table>${rows}</table>`)
    .addTo(map);
});
map.on('mousemove','cisp-fill', () => map.getCanvas().style.cursor='pointer');
map.on('mouseleave','cisp-fill', () => map.getCanvas().style.cursor='');
</script>
</body>
</html>
"""


def write_map(cisp: dict, upp: dict, centroids: dict, window: list[str], out: Path) -> None:
    payload = encode_map_payload(cisp, upp, centroids, window)
    html = MAP_CSS_JS.replace("__ISP_DATA__", payload)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(html)
    log.info("wrote %s (%.1f KB)", out, out.stat().st_size / 1e3)


def load_from_geojson() -> tuple[dict, dict, dict, list[str]]:
    cisp = json.loads((OUT_GEO / "isp_cisp.geojson").read_text())
    upp = json.loads((OUT_GEO / "isp_upp.geojson").read_text())
    centroids = json.loads((OUT_GEO / "isp_centroids.geojson").read_text())
    stats_path = RAW / FILES["stats"]
    window_path = OUT_GEO / "isp_window.json"
    if stats_path.exists():
        _, window = load_stats(stats_path)
    elif window_path.exists():
        window = json.loads(window_path.read_text())
    else:
        raise FileNotFoundError(
            f"Cannot determine ISP window: neither {stats_path} nor {window_path} exists"
        )
    return cisp, upp, centroids, window


def main() -> int:
    ap = argparse.ArgumentParser(prog="etl.isp_map")
    ap.add_argument("--out", default=str(OUT_MAP))
    ap.add_argument("--geojson", action="store_true", help="also write standalone geojson files")
    ap.add_argument(
        "--from-geojson",
        action="store_true",
        help="rebuild map HTML from existing data/processed/isp_*.geojson files",
    )
    args = ap.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")

    cisp, upp, centroids, window = load_from_geojson() if args.from_geojson else build_geojson()
    if args.geojson:
        OUT_GEO.mkdir(parents=True, exist_ok=True)
        for name, data in [
            ("isp_cisp.geojson", cisp),
            ("isp_upp.geojson", upp),
            ("isp_centroids.geojson", centroids),
            ("isp_window.json", window),
        ]:
            (OUT_GEO / name).write_text(json.dumps(data))
            log.info("wrote %s", OUT_GEO / name)
    write_map(cisp, upp, centroids, window, Path(args.out))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

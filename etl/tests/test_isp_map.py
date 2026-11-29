from __future__ import annotations

import base64
import gzip
import json
import re
from pathlib import Path

from etl import isp_map


def _decode_payload_dict(b64_text: str) -> dict:
    raw = gzip.decompress(base64.b64decode("".join(b64_text.split())))
    return json.loads(raw.decode("utf-8"))


def _reconstruct_ring(refs: list[int], arcs: list[list[int]], scale: int) -> list[list[float]]:
    pts_int: list[tuple[int, int]] = []
    for ref in refs:
        arr = arcs[ref] if ref >= 0 else arcs[~ref]
        arc_pts: list[tuple[int, int]] = []
        x = y = 0
        for i in range(0, len(arr), 2):
            x += arr[i]
            y += arr[i + 1]
            arc_pts.append((x, y))
        if ref < 0:
            arc_pts.reverse()
        if not pts_int:
            pts_int.extend(arc_pts)
        else:
            assert pts_int[-1] == arc_pts[0]
            pts_int.extend(arc_pts[1:])
    return [[x / scale, y / scale] for x, y in pts_int]


def _reconstruct_layer(layer: dict, arcs: list[list[int]], scale: int) -> list[dict]:
    cols = layer["tbl"]["cols"]
    rows = layer["tbl"]["rows"]
    features = []
    for idx, (gtype, polys) in enumerate(layer["geoms"]):
        props = dict(zip(cols, rows[idx], strict=True))
        coords = [[_reconstruct_ring(ring, arcs, scale) for ring in poly] for poly in polys]
        features.append(
            {
                "type": "Feature",
                "properties": props,
                "geometry": {
                    "type": "Polygon" if gtype == 0 else "MultiPolygon",
                    "coordinates": coords[0] if gtype == 0 else coords,
                },
            }
        )
    return features


def _synthetic_inputs() -> tuple[dict, dict, dict, list[str]]:
    # Two adjacent polygons sharing an edge (0.01,0)->(0.01,0.02), plus a MultiPolygon
    # containing a sub-meter sliver ring that collapses below 4 distinct 1e5 points.
    cisp = {
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "properties": {
                    "cisp": 1,
                    "territory": "Alpha",
                    "areakm2": 2.5,
                    "crime_total": 100.0,
                    "policiais_mortos": 2,
                    "note": None,
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [
                        [
                            [-43.2000012, -22.9000014],
                            [-43.1900018, -22.9000014],
                            [-43.1900018, -22.8900021],
                            [-43.2000012, -22.8900021],
                            [-43.2000012, -22.9000014],
                        ]
                    ],
                },
            },
            {
                "type": "Feature",
                "properties": {
                    "cisp": 2,
                    "territory": "Beta",
                    "areakm2": 3.75,
                    "crime_total": 25.0,
                    "policiais_mortos": 0,
                    "note": "ok",
                },
                "geometry": {
                    "type": "MultiPolygon",
                    "coordinates": [
                        [
                            [
                                [-43.1900018, -22.9000014],
                                [-43.1800023, -22.9000014],
                                [-43.1800023, -22.8900021],
                                [-43.1900018, -22.8900021],
                                [-43.1900018, -22.9000014],
                            ]
                        ],
                        [
                            [
                                [-43.1500001, -22.8500001],
                                [-43.1500002, -22.8500001],
                                [-43.1500002, -22.8500002],
                                [-43.1500001, -22.8500001],
                            ]
                        ],
                    ],
                },
            },
        ],
    }
    # Isolated closed loop UPP inside CISP 1, plus duplicate loop in reverse winding.
    upp = {
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "properties": {"name": "U1", "areakm2": 0.5},
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [
                        [
                            [-43.198, -22.898],
                            [-43.192, -22.898],
                            [-43.192, -22.892],
                            [-43.198, -22.892],
                            [-43.198, -22.898],
                        ]
                    ],
                },
            },
            {
                "type": "Feature",
                "properties": {"name": "U2", "areakm2": 0.5},
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [
                        [
                            [-43.192, -22.892],
                            [-43.192, -22.898],
                            [-43.198, -22.898],
                            [-43.198, -22.892],
                            [-43.192, -22.892],
                        ]
                    ],
                },
            },
        ],
    }
    centroids = {
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "properties": {"policiais_mortos": 2},
                "geometry": {"type": "Point", "coordinates": [-43.195002, -22.895003]},
            },
            {
                "type": "Feature",
                "properties": {"policiais_mortos": 0},
                "geometry": {"type": "Point", "coordinates": [-43.185001, -22.895004]},
            },
        ],
    }
    window = ["2025m07", "2026m06"]
    return cisp, upp, centroids, window


def test_encode_map_payload_roundtrip_and_sharing() -> None:
    cisp, upp, centroids, window = _synthetic_inputs()
    b64_1 = isp_map.encode_map_payload(cisp, upp, centroids, window)
    b64_2 = isp_map.encode_map_payload(cisp, upp, centroids, window)
    assert b64_1 == b64_2  # deterministic gzip (mtime=0)

    gz_bytes = base64.b64decode("".join(b64_1.split()))
    assert gz_bytes[4:8] == b"\x00\x00\x00\x00"  # deterministic mtime=0 in gzip header

    payload = _decode_payload_dict(b64_1)
    assert payload["window"] == window
    scale = payload["scale"]
    arcs = payload["arcs"]

    # 5 total rings (3 CISP + 2 UPP): CISP 1 & 2 split into 3 arcs (1 shared border),
    # sliver is 1 arc, and the 2 UPP loops (forward + reversed) share 1 arc -> 5 arcs total.
    # Total encoded arc vertices must be strictly less than total input ring vertices.
    total_input_verts = sum(
        len(ring)
        for fc in (cisp, upp)
        for feat in fc["features"]
        for poly in (
            [feat["geometry"]["coordinates"]]
            if feat["geometry"]["type"] == "Polygon"
            else feat["geometry"]["coordinates"]
        )
        for ring in poly
    )
    total_arc_verts = sum(len(a) // 2 for a in arcs)
    assert total_arc_verts < total_input_verts
    # UPP[0] and UPP[1] are identical loops with opposite winding -> ref and ~ref of same arc.
    upp0_ref = payload["upp"]["geoms"][0][1][0][0][0]
    upp1_ref = payload["upp"]["geoms"][1][1][0][0][0]
    assert upp1_ref == ~upp0_ref

    rec_cisp = _reconstruct_layer(payload["cisp"], arcs, scale)
    rec_upp = _reconstruct_layer(payload["upp"], arcs, scale)
    assert len(rec_cisp) == len(cisp["features"])
    assert len(rec_upp) == len(upp["features"])

    for orig_layer, rec_layer in [(cisp["features"], rec_cisp), (upp["features"], rec_upp)]:
        for orig_f, rec_f in zip(orig_layer, rec_layer, strict=True):
            for k, v in orig_f["properties"].items():
                expected = int(v) if isinstance(v, float) and v.is_integer() else v
                assert rec_f["properties"][k] == expected
            og = orig_f["geometry"]
            rg = rec_f["geometry"]
            assert og["type"] == rg["type"]
            orig_polys = [og["coordinates"]] if og["type"] == "Polygon" else og["coordinates"]
            rec_polys = [rg["coordinates"]] if rg["type"] == "Polygon" else rg["coordinates"]
            for op, rp in zip(orig_polys, rec_polys, strict=True):
                for oring, rring in zip(op, rp, strict=True):
                    assert len(rring) >= 4
                    assert rring[0] == rring[-1]
                    rset = {(pt[0], pt[1]) for pt in rring}
                    for ox, oy in oring:
                        qx = round(ox * scale) / scale
                        qy = round(oy * scale) / scale
                        assert (qx, qy) in rset
                        assert abs(ox - qx) <= 5e-6 + 1e-12
                        assert abs(oy - qy) <= 5e-6 + 1e-12

    assert len(payload["cent"]) == len(centroids["features"])
    for orig_c, (ix, iy, deaths) in zip(centroids["features"], payload["cent"], strict=True):
        ox, oy = orig_c["geometry"]["coordinates"]
        assert abs(ox - ix / scale) <= 5e-6 + 1e-12
        assert abs(oy - iy / scale) <= 5e-6 + 1e-12
        assert deaths == orig_c["properties"]["policiais_mortos"]


def test_write_map_structure(tmp_path: Path) -> None:
    cisp, upp, centroids, window = _synthetic_inputs()
    out = tmp_path / "map.html"
    isp_map.write_map(cisp, upp, centroids, window, out)
    text = out.read_text("utf-8")
    assert '<script id="isp-data" type="application/gzip+base64">' in text
    lines = text.splitlines()
    assert len(lines) < 350
    assert max(len(line) for line in lines) <= 160


def test_generated_map_html_if_present() -> None:
    map_path = Path("maps/isp-crime-police.html")
    if not map_path.exists():
        return
    text = map_path.read_text("utf-8")
    lines = text.splitlines()
    assert max(len(line) for line in lines) <= 160
    m = re.search(
        r'<script id="isp-data" type="application/gzip\+base64">\s*(.*?)\s*</script>',
        text,
        re.DOTALL,
    )
    assert m is not None
    payload = _decode_payload_dict(m.group(1))
    scale = payload["scale"]
    arcs = payload["arcs"]
    rec_cisp = _reconstruct_layer(payload["cisp"], arcs, scale)
    rec_upp = _reconstruct_layer(payload["upp"], arcs, scale)
    assert len(rec_cisp) == 137
    assert len(rec_upp) == 16
    assert len(payload["cent"]) == 137
    for feat in rec_cisp + rec_upp:
        g = feat["geometry"]
        polys = [g["coordinates"]] if g["type"] == "Polygon" else g["coordinates"]
        for poly in polys:
            for ring in poly:
                assert len(ring) >= 4
                assert ring[0] == ring[-1]

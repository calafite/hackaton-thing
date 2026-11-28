import { useEffect, useRef } from "react";
import * as maplibregl from "maplibre-gl";
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url";
import "maplibre-gl/dist/maplibre-gl.css";
import { cellToBoundary, isValidCell } from "h3-js";
import type { Instance, PlanResponse } from "../types";
import { cellCoverage } from "../localSolver";
import { unitTypeLabel, zoneTierLabel } from "../displayLabels";

maplibregl.setWorkerUrl(workerUrl);

const TYPE_COLOR: Record<string, string> = {
  StandardPatrol: "#d9ffe9",
  MotoPatrol: "#2fb1c9",
  TacticalUnit: "#a04fd4",
};

interface Props {
  instance: Instance | null;
  plan: PlanResponse | null;
  showRoutes: boolean;
  showCells: boolean;
  maxRoutes: number;
}

const hasHexagon = (c: Instance["microzones"][number]) => !!c.h3_index && isValidCell(c.h3_index);

// Demand shown as colour strength: sqrt-scaled against the instance's P95 so a
// few extreme cells do not wash out the rest.
function demandIntensity(inst: Instance): number[] {
  const sorted = inst.microzones.map((c) => c.weighted_crimes).sort((a, b) => a - b);
  const p95 = sorted[Math.floor(0.95 * (sorted.length - 1))] || 1;
  return inst.microzones.map((c) => Math.min(1, Math.sqrt(c.weighted_crimes / p95)));
}

// Point markers only for cells that cannot be drawn as a hexagon.
function cellsGeojson(inst: Instance, cov: ReturnType<typeof cellCoverage> | null) {
  const uncovered = cov?.uncovered;
  const intensity = demandIntensity(inst);
  return {
    type: "FeatureCollection" as const,
    features: inst.microzones.flatMap((c, i) => hasHexagon(c) ? [] : [{
      type: "Feature" as const,
      geometry: { type: "Point" as const, coordinates: [c.lon, c.lat] },
      properties: {
        cell_id: c.cell_id,
        zone_tier: c.zone_tier,
        demand: c.weighted_crimes,
        intensity: intensity[i],
        coverage: uncovered ? 1 - uncovered[i] : 0,
        solved: cov ? 1 : 0,
      },
    }]),
  };
}

// h3-js returns [lat, lng] pairs; GeoJSON polygons need [lng, lat] closed rings
function hexagonsGeojson(inst: Instance, cov: ReturnType<typeof cellCoverage> | null) {
  const uncovered = cov?.uncovered;
  const intensity = demandIntensity(inst);
  return {
    type: "FeatureCollection" as const,
    features: inst.microzones.flatMap((c, i) => {
      // synthetic instances use placeholder indexes like "synthetic"; invalid cells would throw in cellToBoundary
      if (!hasHexagon(c)) return [];
      const ring = cellToBoundary(c.h3_index!).map(([lat, lng]) => [lng, lat] as [number, number]);
      ring.push(ring[0]);
      return [{
        type: "Feature" as const,
        geometry: { type: "Polygon" as const, coordinates: [ring] },
        properties: {
          cell_id: c.cell_id,
          zone_tier: c.zone_tier,
          demand: c.weighted_crimes,
          intensity: intensity[i],
          coverage: uncovered ? 1 - uncovered[i] : 0,
          solved: cov ? 1 : 0,
        },
      }];
    }),
  };
}

function pbsGeojson(inst: Instance, plan: PlanResponse | null) {
  const byPb = new Map<number, string[]>();
  for (const a of plan?.recommended_allocation.assignments ?? []) {
    byPb.set(a.pb_id, [...(byPb.get(a.pb_id) ?? []), a.unit_type]);
  }
  const features = inst.base_points.map((pb) => {
    const types = byPb.get(pb.pb_id) ?? [];
    const counts: Record<string, number> = {};
    for (const type of types) counts[type] = (counts[type] ?? 0) + 1;
    return {
      type: "Feature" as const,
      geometry: { type: "Point" as const, coordinates: [pb.lon, pb.lat] },
      properties: {
        pb_id: pb.pb_id,
        name: pb.name,
        zone_tier: pb.zone_tier,
        perimeter: pb.is_perimeter_access ? 1 : 0,
        assigned: types.length,
        n_std: counts.StandardPatrol ?? 0,
        n_moto: counts.MotoPatrol ?? 0,
        n_tac: counts.TacticalUnit ?? 0,
        unit_types: types.map(unitTypeLabel).join(", "),
        unit_color: types.length ? (TYPE_COLOR[types[0]] ?? "#888") : "#8a90a0",
      },
    };
  });
  return {
    unassigned: {
      type: "FeatureCollection" as const,
      features: plan ? features.filter((f) => f.properties.assigned === 0) : features,
    },
    assigned: {
      type: "FeatureCollection" as const,
      features: plan ? features.filter((f) => f.properties.assigned > 0) : [],
    },
  };
}

function routesGeojson(inst: Instance, plan: PlanResponse, maxRoutes: number) {
  const cov = cellCoverage(inst, plan.recommended_allocation.assignments, plan.meta);
  const pbOf = new Map(inst.base_points.map((p) => [p.pb_id, p]));
  const demand = inst.microzones.map((c) => c.weighted_crimes);
  const order = inst.microzones
    .map((_c, i) => ({ i, w: demand[i] * (1 - cov.uncovered[i]) }))
    .filter((d) => d.w > 0)
    .sort((a, b) => b.w - a.w)
    .slice(0, maxRoutes);
  return {
    type: "FeatureCollection" as const,
    features: order.flatMap(({ i }) => {
      const pbId = cov.bestPb[i];
      const pb = pbId >= 0 ? pbOf.get(pbId) : null;
      if (!pb) return [];
      const c = inst.microzones[i];
      return [{
        type: "Feature" as const,
        geometry: {
          type: "LineString" as const,
          coordinates: [[pb.lon, pb.lat], [c.lon, c.lat]],
        },
        properties: { cell_id: c.cell_id, minutes: cov.bestT[i], coverage: 1 - cov.uncovered[i] },
      }];
    }),
  };
}

export function MapView({ instance, plan, showRoutes, showCells, maxRoutes }: Props) {
  const ref = useRef<HTMLDivElement>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const fittedFor = useRef<Instance | null>(null);

  useEffect(() => {
    if (!ref.current || mapRef.current) return;
    const map = new maplibregl.Map({
      container: ref.current,
      // keyless OSM vector tiles (openfreemap.org) — CARTO raster is key-gated now
      style: "https://tiles.openfreemap.org/styles/dark",
      center: [-46.63, -23.55],
      zoom: 9.6,
    });
    map.addControl(new maplibregl.NavigationControl(), "bottom-right");
    map.on("load", () => {
      map.addSource("cells", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
      map.addSource("pbs", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
      map.addSource("units", {
        type: "geojson",
        data: { type: "FeatureCollection", features: [] },
        cluster: true,
        clusterMaxZoom: 13,
        clusterRadius: 50,
        clusterProperties: {
          units: ["+", ["get", "assigned"]],
          std: ["+", ["get", "n_std"]],
          moto: ["+", ["get", "n_moto"]],
          tac: ["+", ["get", "n_tac"]],
        },
      });
      map.addSource("routes", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
      map.addSource("hexagons", { type: "geojson", data: { type: "FeatureCollection", features: [] } });

      const tierColor: maplibregl.ExpressionSpecification = [
        "match", ["get", "zone_tier"],
        "HighArmedRisk", "#c0392b",
        "RestrictedRoad", "#e0a63c",
        "#5b8dd9",
      ];
      const covColor: maplibregl.ExpressionSpecification = [
        "interpolate", ["linear"], ["get", "coverage"],
        0, "#3a3f4c", 0.35, "#7a5fb0", 0.6, "#2f9e6e", 0.85, "#7ef0c4",
      ];
      // HighArmedRisk hexagons keep their tier colour once a plan is shown; the
      // cell marker on top still carries the coverage colour.
      const keepsTier: maplibregl.ExpressionSpecification = [
        "any", ["==", ["get", "solved"], 0], ["==", ["get", "zone_tier"], "HighArmedRisk"],
      ];
      map.addLayer({
        id: "hexagons-fill", type: "fill", source: "hexagons",
        paint: {
          "fill-color": ["case", keepsTier, tierColor, covColor],
          "fill-opacity": ["interpolate", ["linear"], ["get", "intensity"], 0, 0.04, 1, 0.62],
        },
      });
      map.addLayer({
        id: "hexagons-line", type: "line", source: "hexagons",
        paint: {
          "line-color": ["case", keepsTier, tierColor, covColor],
          "line-width": 0.8,
          "line-opacity": ["interpolate", ["linear"], ["get", "intensity"], 0, 0.2, 1, 0.7],
        },
      });

      map.addLayer({
        id: "routes", type: "line", source: "routes",
        paint: {
          "line-color": ["interpolate", ["linear"], ["get", "coverage"], 0.1, "#3b4150", 0.9, "#7ef0c4"],
          "line-width": 1.2,
          "line-opacity": 0.55,
        },
      });
      map.addLayer({
        id: "cells", type: "circle", source: "cells",
        paint: {
          "circle-radius": 4,
          "circle-opacity": ["interpolate", ["linear"], ["get", "intensity"], 0, 0.15, 1, 0.9],
          "circle-stroke-width": 0.4,
          "circle-stroke-color": "#0b0d11",
          "circle-color": [
            "case",
            ["==", ["get", "solved"], 0],
            ["match", ["get", "zone_tier"], "HighArmedRisk", "#c0392b", "RestrictedRoad", "#e0a63c", "#5b8dd9"],
            ["interpolate", ["linear"], ["get", "coverage"], 0, "#3a3f4c", 0.35, "#7a5fb0", 0.6, "#2f9e6e", 0.85, "#7ef0c4"],
          ],
        },
      });
      map.addLayer({
        id: "pbs", type: "circle", source: "pbs",
        paint: {
          // unassigned PBs stay small and faint so dense instances remain readable
          // radius follows zoom so staffed PBs do not swamp the city-wide view
          "circle-radius": [
            "interpolate", ["linear"], ["zoom"],
            9, ["step", ["get", "assigned"], 1.2, 1, 3, 2, 3.5, 3, 4, 4, 4.5],
            13, ["step", ["get", "assigned"], 2, 1, 7, 2, 8, 3, 9, 4, 10],
          ],
          "circle-color": ["get", "unit_color"],
          "circle-opacity": ["case", ["==", ["get", "assigned"], 0], 0.6, 1],
          "circle-stroke-width": [
            "interpolate", ["linear"], ["zoom"],
            9, ["case", ["==", ["get", "assigned"], 0], ["get", "perimeter"], ["==", ["get", "perimeter"], 1], 1.2, 0.8],
            13, ["case", ["==", ["get", "assigned"], 0], ["get", "perimeter"], ["==", ["get", "perimeter"], 1], 2.4, 1.4],
          ],
          // staffed PBs get a white ring for contrast; an empty perimeter PB keeps its yellow outline
          "circle-stroke-color": ["case", ["==", ["get", "assigned"], 0], "#f1c40f", "#ffffff"],
        },
      });
      map.addLayer({
        id: "units-cluster", type: "circle", source: "units",
        filter: ["has", "point_count"],
        paint: {
          "circle-radius": ["step", ["get", "units"], 14, 50, 18, 200, 24, 1000, 30],
          "circle-color": [
            "case",
            ["all", [">=", ["get", "std"], ["get", "moto"]], [">=", ["get", "std"], ["get", "tac"]]],
            TYPE_COLOR.StandardPatrol,
            [">=", ["get", "moto"], ["get", "tac"]],
            TYPE_COLOR.MotoPatrol,
            TYPE_COLOR.TacticalUnit,
          ],
          "circle-opacity": 0.85,
          "circle-stroke-width": 1.5,
          "circle-stroke-color": "#0b0d11",
        },
      });
      map.addLayer({
        id: "units-cluster-count", type: "symbol", source: "units",
        filter: ["has", "point_count"],
        layout: {
          "text-field": ["number-format", ["get", "units"], { locale: "pt-BR" }],
          "text-size": 12,
          "text-font": ["Noto Sans Bold"],
          "text-allow-overlap": true,
        },
        paint: { "text-color": "#fff", "text-halo-color": "#000", "text-halo-width": 1.5 },
      });
      map.addLayer({
        id: "units-point", type: "circle", source: "units",
        filter: ["!", ["has", "point_count"]],
        paint: {
          "circle-radius": [
            "interpolate", ["linear"], ["zoom"],
            9, ["step", ["get", "assigned"], 1.2, 1, 3, 2, 3.5, 3, 4, 4, 4.5],
            13, ["step", ["get", "assigned"], 2, 1, 7, 2, 8, 3, 9, 4, 10],
          ],
          "circle-color": ["get", "unit_color"],
          "circle-stroke-width": [
            "interpolate", ["linear"], ["zoom"],
            9, ["case", ["==", ["get", "perimeter"], 1], 1.2, 0.8],
            13, ["case", ["==", ["get", "perimeter"], 1], 2.4, 1.4],
          ],
          "circle-stroke-color": "#ffffff",
        },
      });
      map.addLayer({
        id: "units-point-label", type: "symbol", source: "units",
        filter: ["!", ["has", "point_count"]],
        layout: {
          "text-field": ["to-string", ["get", "assigned"]],
          "text-size": ["interpolate", ["linear"], ["zoom"], 9, 8, 13, 11],
          "text-font": ["Noto Sans Bold"],
          "text-offset": [0, -1.4],
        },
        paint: { "text-color": "#fff", "text-halo-color": "#000", "text-halo-width": 1.5 },
      });

      const cellPopup = (e: maplibregl.MapMouseEvent & { features?: maplibregl.MapGeoJSONFeature[] }) => {
        const p = e.features?.[0]?.properties;
        if (!p) return;
        new maplibregl.Popup({ closeButton: false })
          .setLngLat(e.lngLat)
          .setHTML(`<b>Célula ${p.cell_id}</b><br/>Classificação: ${zoneTierLabel(String(p.zone_tier))}<br/>Ocorrências ponderadas: ${(+p.demand).toFixed(0)}<br/>Cobertura: ${(p.coverage * 100).toFixed(0)}%`)
          .addTo(map);
      };
      const pbPopup = (e: maplibregl.MapMouseEvent & { features?: maplibregl.MapGeoJSONFeature[] }) => {
        const p = e.features?.[0]?.properties;
        if (!p) return;
        new maplibregl.Popup()
          .setLngLat(e.lngLat)
          .setHTML(`<b>${p.name || `PB ${p.pb_id}`}</b><br/>Classificação: ${zoneTierLabel(String(p.zone_tier))}${p.perimeter ? " · acesso pelo perímetro" : ""}<br/>Unidades: ${p.assigned ? p.unit_types : "—"}`)
          .addTo(map);
      };
      const markerLayers = ["units-point", "units-cluster", "pbs"];
      map.on("click", "cells", (e) => {
        if (map.queryRenderedFeatures(e.point, { layers: markerLayers }).length) return;
        cellPopup(e);
      });
      map.on("click", "hexagons-fill", (e) => {
        // circle markers render on top; when both layers are hit, let the marker's popup win
        if (map.queryRenderedFeatures(e.point, { layers: ["cells", ...markerLayers] }).length) return;
        cellPopup(e);
      });
      map.on("click", "pbs", (e) => {
        // team markers render above unassigned base points; let them handle the click
        if (map.queryRenderedFeatures(e.point, { layers: ["units-point", "units-cluster"] }).length) return;
        pbPopup(e);
      });
      map.on("click", "units-point", pbPopup);
      map.on("click", "units-cluster", async (e) => {
        const feature = e.features?.[0];
        const clusterId = Number(feature?.properties?.cluster_id);
        if (!feature || !Number.isFinite(clusterId) || feature.geometry.type !== "Point") return;
        const zoom = await (map.getSource("units") as maplibregl.GeoJSONSource).getClusterExpansionZoom(clusterId);
        map.easeTo({ center: feature.geometry.coordinates as [number, number], zoom });
      });
      for (const l of ["cells", "pbs", "units-cluster", "units-point", "units-point-label", "hexagons-fill"]) {
        map.on("mouseenter", l, () => (map.getCanvas().style.cursor = "pointer"));
        map.on("mouseleave", l, () => (map.getCanvas().style.cursor = ""));
      }
    });
    mapRef.current = map;
    return () => { map.remove(); mapRef.current = null; };
  }, []);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !instance || !map.isStyleLoaded()) return;
    const cov = plan ? cellCoverage(instance, plan.recommended_allocation.assignments, plan.meta) : null;
    (map.getSource("cells") as maplibregl.GeoJSONSource)?.setData(cellsGeojson(instance, cov));
    (map.getSource("hexagons") as maplibregl.GeoJSONSource)?.setData(hexagonsGeojson(instance, cov));
    const pbData = pbsGeojson(instance, plan);
    (map.getSource("pbs") as maplibregl.GeoJSONSource)?.setData(pbData.unassigned);
    (map.getSource("units") as maplibregl.GeoJSONSource)?.setData(pbData.assigned);
    map.setLayerZoomRange("pbs", plan ? 12 : 0, 24);
    (map.getSource("routes") as maplibregl.GeoJSONSource)?.setData(
      plan && showRoutes
        ? routesGeojson(instance, plan, maxRoutes)
        : { type: "FeatureCollection", features: [] },
    );
    if (fittedFor.current !== instance) {
      const lons = instance.microzones.map((c) => c.lon);
      const lats = instance.microzones.map((c) => c.lat);
      map.fitBounds(
        [[Math.min(...lons), Math.min(...lats)], [Math.max(...lons), Math.max(...lats)]],
        { padding: 60, duration: 800 },
      );
      fittedFor.current = instance;
    }
  }, [instance, plan, showRoutes, maxRoutes]);

  // wait for style load before first data push
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !instance) return;
    const onLoad = () => {
      (map.getSource("cells") as maplibregl.GeoJSONSource)?.setData(cellsGeojson(instance, null));
      (map.getSource("hexagons") as maplibregl.GeoJSONSource)?.setData(hexagonsGeojson(instance, null));
      const pbData = pbsGeojson(instance, null);
      (map.getSource("pbs") as maplibregl.GeoJSONSource)?.setData(pbData.unassigned);
      (map.getSource("units") as maplibregl.GeoJSONSource)?.setData(pbData.assigned);
      map.setLayerZoomRange("pbs", 0, 24);
      if (fittedFor.current !== instance) {
        const lons = instance.microzones.map((c) => c.lon);
        const lats = instance.microzones.map((c) => c.lat);
        map.fitBounds([[Math.min(...lons), Math.min(...lats)], [Math.max(...lons), Math.max(...lats)]], { padding: 60 });
        fittedFor.current = instance;
      }
    };
    if (map.isStyleLoaded()) onLoad();
    else map.once("load", onLoad);
  }, [instance]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !map.isStyleLoaded()) return;
    for (const l of ["cells", "hexagons-fill", "hexagons-line"]) {
      map.setLayoutProperty(l, "visibility", showCells ? "visible" : "none");
    }
  }, [showCells]);

  return <div ref={ref} className="map" />;
}

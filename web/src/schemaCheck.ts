// Lightweight instance validation for the upload flow and the chatbot's
// "convert my instance" helper. Not a full JSON-schema engine — reports the
// contract's required fields + plausible auto-fixes.

import type { Instance } from "./types";

export interface CheckResult {
  ok: boolean;
  errors: string[];
  warnings: string[];
  fixes: string[];
}

const REQ_TOP = ["schema", "metadata", "unit_catalog", "regions", "microzones", "base_points", "travel_pb_to_cell", "travel_pb_to_pb"];
const REQ_CELL = ["cell_id", "lat", "lon", "region_id", "zone_tier", "weighted_crimes", "pop_density_norm", "circulation_poi_norm", "vulnerability_norm"];
const REQ_PB = ["pb_id", "external_id", "name", "lat", "lon", "region_id", "zone_tier", "is_perimeter_access", "allowed_unit_types", "min_paired_units", "max_units"];
const REQ_PAIR = ["pb_id", "cell_id", "car_minutes", "moto_minutes", "perimeter_factor"];
const REQ_REGION = ["region_id", "name", "coverage_floor", "max_response_min", "max_units"];
const REQ_UNIT = ["unit_type", "unit_cost", "p_max", "tau_sla_min", "kappa", "t_cutoff_min", "allowed_zone_tiers", "high_risk_min_paired"];

type Obj = Record<string, unknown>;

function missing(rec: Obj, req: string[]): string[] {
  return req.filter((k) => !(k in rec));
}

export function checkInstance(raw: unknown): CheckResult {
  const errors: string[] = [];
  const warnings: string[] = [];
  const fixes: string[] = [];
  if (typeof raw !== "object" || raw === null) {
    return { ok: false, errors: ["o documento não é um objeto JSON"], warnings, fixes };
  }
  const doc = raw as Partial<Instance> & Obj;
  for (const k of missing(doc, REQ_TOP)) errors.push(`campo de nível superior "${k}" ausente`);
  if (errors.length) return { ok: false, errors, warnings, fixes };
  if (doc.schema !== 1) errors.push(`"schema" deve ser 1; recebido: ${JSON.stringify(doc.schema)}`);

  const cells = doc.microzones as unknown as Obj[];
  const pbs = doc.base_points as unknown as Obj[];
  const pairs = doc.travel_pb_to_cell as unknown as Obj[];
  const regions = doc.regions as unknown as Obj[];
  const catalog = doc.unit_catalog as unknown as Obj[];

  for (const k of missing(cells[0], REQ_CELL)) errors.push(`microzones[0]: campo "${k}" ausente`);
  for (const k of missing(pbs[0], REQ_PB)) errors.push(`base_points[0]: campo "${k}" ausente`);
  for (const k of missing(pairs[0] ?? {}, REQ_PAIR)) errors.push(`travel_pb_to_cell[0]: campo "${k}" ausente`);
  for (const k of missing(regions[0] ?? {}, REQ_REGION)) errors.push(`regions[0]: campo "${k}" ausente`);
  for (const k of missing(catalog[0] ?? {}, REQ_UNIT)) errors.push(`unit_catalog[0]: campo "${k}" ausente`);
  if (catalog.some((u) => u.available_units == null)) {
    warnings.push("unit_catalog sem available_units — informe quantos veículos de cada tipo existem para que o planejador possa usar toda a frota");
  }

  if (errors.length) return { ok: false, errors, warnings, fixes };

  const inst = doc as Instance;
  const cellIds = new Set(inst.microzones.map((c) => c.cell_id));
  const pbIds = new Set(inst.base_points.map((p) => p.pb_id));
  const regionIds = new Set(inst.regions.map((r) => r.region_id));
  const types = new Set(inst.unit_catalog.map((u) => u.unit_type));

  const orphanPairs = inst.travel_pb_to_cell.filter((t) => !cellIds.has(t.cell_id) || !pbIds.has(t.pb_id));
  if (orphanPairs.length) errors.push(`${orphanPairs.length} pares de deslocamento referenciam pb_id/cell_id desconhecidos`);
  const cellRegions = new Set(inst.microzones.map((c) => c.region_id));
  for (const r of cellRegions) if (!regionIds.has(r)) warnings.push(`region_id "${r}" da microzona não consta em regions[]`);

  for (const pb of inst.base_points) {
    for (const t of pb.allowed_unit_types) {
      if (!types.has(t)) errors.push(`pb_id=${pb.pb_id}: allowed_unit_type "${t}" não consta em unit_catalog`);
    }
    if (pb.max_units < pb.min_paired_units) {
      errors.push(`pb_id=${pb.pb_id}: max_units (${pb.max_units}) < min_paired_units (${pb.min_paired_units})`);
    }
  }
  if (!inst.microzones.some((c) => c.pop_age_norm != null)) {
    warnings.push("pop_age_norm ausente — a composição demográfica usa apenas a densidade populacional");
  }
  if (!inst.regions.every((r) => r.pop_density != null)) {
    warnings.push("alguns setores não têm pop_density/pop_age_index — diagnósticos de equidade limitados");
  }
  if (inst.travel_pb_to_pb.length === 0) {
    warnings.push("travel_pb_to_pb vazio — /rebalance não terá tempos de deslocamento");
  }
  const tiers = new Set(inst.microzones.map((c) => c.zone_tier));
  for (const t of tiers) {
    if (!inst.unit_catalog.some((u) => u.allowed_zone_tiers.includes(t))) {
      warnings.push(`zone_tier "${t}" não pode ser coberto por nenhum tipo de unidade, exceto por conexões de perímetro`);
    }
  }
  if (inst.travel_pb_to_cell.some((t) => t.perimeter_factor === undefined)) {
    fixes.push("perimeter_factor ausente nos pares de deslocamento — use 1,0 como padrão durante a conversão");
  }
  return { ok: errors.length === 0, errors, warnings, fixes };
}

export const CONVERSION_CHECKLIST = `Para converter dados em uma instância (schema v1), inclua:
• schema: 1
• metadata: {instance_id, region_name, data_source, synthetic_fallback_used, demand_epsilon_base}
• unit_catalog: tipos de unidade com {unit_type, unit_cost, p_max, tau_sla_min, kappa, t_cutoff_min, allowed_zone_tiers, high_risk_min_paired, available_units (quantos veículos desse tipo existem)}
• regions: {region_id, name, coverage_floor (0-1), max_response_min, max_units (int≥1)} — pop_density e pop_age_index são opcionais
• microzones: {cell_id (int), lat, lon, region_id, zone_tier ("RegularUrban"|"RestrictedRoad"|"HighArmedRisk"), weighted_crimes, pop_density_norm, circulation_poi_norm, vulnerability_norm} (+ pop_age_norm opcional) — todas as normas em [0,1]
• base_points: {pb_id (int), external_id, name, lat, lon, region_id, zone_tier, is_perimeter_access, allowed_unit_types[], min_paired_units≥1, max_units≥min_paired}
• travel_pb_to_cell: {pb_id, cell_id, car_minutes, moto_minutes, perimeter_factor} — esparso, apenas pares alcançáveis
• travel_pb_to_pb: {from_pb_id, to_pb_id, car_minutes, moto_minutes}
Envie como "instance" em POST /plan ou hospede e informe "instance_ref".`;

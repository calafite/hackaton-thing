// Local dev solver — browser-side implementation of the spec coverage math
// (lazy greedy over p_ij kernels + sizing-curve metrics). Used only when the
// Rust backend is unreachable or "local" mode is selected; the UI labels its
// output accordingly. Mirrors specs/02 §4 and specs/04 §4.

import type { Instance, PlanRequest, PlanResponse, SizingPoint, RegionStats } from "./types";
import { unitTypeLabel } from "./displayLabels";

const T_PEN = 15.0;

const PRESETS: Record<string, { w1: number; w2: number; w3: number; cov: number; resp: number; elbow: number; lambda2: number }> = {
  stable_low_move: { w1: 0.4, w2: 0.3, w3: 0.3, cov: 80, resp: 6.0, elbow: 1.0, lambda2: 2.0 },
  balanced: { w1: 0.35, w2: 0.35, w3: 0.3, cov: 85, resp: 5.0, elbow: 0.8, lambda2: 1.5 },
  max_response: { w1: 0.25, w2: 0.45, w3: 0.3, cov: 90, resp: 4.2, elbow: 0.5, lambda2: 1.0 },
};

interface Edge { cell: number; car: number; moto: number; gamma: number }

export function solveLocal(inst: Instance, req: PlanRequest): PlanResponse {
  const t0 = performance.now();
  const preset = PRESETS[req.preset ?? "balanced"] ?? PRESETS.balanced;
  const slaCov = req.sla?.min_coverage_pct ?? preset.cov;
  const slaResp = req.sla?.max_mean_response_min ?? preset.resp;
  const epsElbow = req.sla?.elbow_min_marginal_gain_pct ?? preset.elbow;
  const epsBase = inst.metadata.demand_epsilon_base;

  const nCells = inst.microzones.length;
  const cellIdx = new Map(inst.microzones.map((c, i) => [c.cell_id, i]));
  const pbIdx = new Map(inst.base_points.map((p, j) => [p.pb_id, j]));

  const regionIds = [...new Set(inst.microzones.map((c) => c.region_id))];
  const regionIx = new Map(regionIds.map((r, i) => [r, i]));
  const floor = new Map(inst.regions.map((r) => [r.region_id, r.coverage_floor]));

  // D_i = ln(1+wc) * (w1*Demog + w2*circ + w3*vuln + eps); Demog falls back to
  // pure density when no pop_age data exists (specs/02 §3).
  const anyAge = inst.microzones.some((c) => c.pop_age_norm != null);
  const demand = inst.microzones.map((c) => {
    const demog = anyAge
      ? 0.65 * c.pop_density_norm + 0.35 * (c.pop_age_norm ?? 0)
      : c.pop_density_norm;
    return Math.log1p(c.weighted_crimes) * (preset.w1 * demog + preset.w2 * c.circulation_poi_norm + preset.w3 * c.vulnerability_norm + epsBase);
  });
  const regionDemand = demand.reduce((acc, d, i) => {
    const r = regionIx.get(inst.microzones[i].region_id)!;
    acc[r] += d; return acc;
  }, new Array<number>(regionIds.length).fill(0));
  const totalDemand = demand.reduce((a, b) => a + b, 0);

  const edges: Edge[][] = inst.base_points.map(() => []);
  for (const tp of inst.travel_pb_to_cell) {
    const j = pbIdx.get(tp.pb_id), i = cellIdx.get(tp.cell_id);
    if (j === undefined || i === undefined) continue;
    edges[j].push({ cell: i, car: tp.car_minutes, moto: tp.moto_minutes, gamma: tp.perimeter_factor });
  }

  const specOf = new Map(inst.unit_catalog.map((u) => [u.unit_type, u]));
  const kernel = (_j: number, type: string, e: Edge): { p: number; t: number } => {
    const u = specOf.get(type);
    if (!u) return { p: 0, t: Infinity };
    const t = type === "MotoPatrol" ? e.moto : e.car;
    if (t > u.t_cutoff_min) return { p: 0, t };
    const tier = inst.microzones[e.cell].zone_tier;
    if (e.gamma >= 1 && !u.allowed_zone_tiers.includes(tier)) return { p: 0, t };
    return { p: u.p_max * e.gamma / (1 + Math.exp(u.kappa * (t - u.tau_sla_min))), t };
  };

  // ---- incremental greedy with atomic paired blocks ----
  const uncovered = new Array<number>(nCells).fill(1);
  const bestT = new Array<number>(nCells).fill(T_PEN);
  const unitsAtPb = new Array<number>(inst.base_points.length).fill(0);
  const unitsInRegion = new Map<string, number>();
  const declared = inst.unit_catalog.some((u) => u.available_units != null)
    ? Object.fromEntries(inst.unit_catalog.map((u) => [u.unit_type, u.available_units ?? 0]))
    : {};
  const pool: Record<string, number> = { ...(req.fleet_pool ?? declared) };
  const hasPool = Object.keys(pool).length > 0;
  const regionCap = new Map(inst.regions.map((r) => [r.region_id, r.max_units]));

  const regionOf = (pbId: number) => inst.base_points[pbIdx.get(pbId)!].region_id;
  const regionCapOk = (pbId: number, add: number) => {
    const r = regionOf(pbId);
    const cap = regionCap.get(r) ?? Infinity;
    return (unitsInRegion.get(r) ?? 0) + add <= cap;
  };

  // Deficit-aware weights: cells in regions below their coverage floor get a
  // gain multiplier so the greedy serves equity floors instead of only chasing
  // the densest demand (specs/04 equity doctrine). Recomputed per iteration —
  // selection-only; all reported metrics use raw demand.
  const EQUITY_BETA = 3 * preset.lambda2;  // floor-penalty weight scaled per preset (specs/06 §4)
  const cellRegion = inst.microzones.map((c) => regionIx.get(c.region_id)!);
  const gainW = new Array<number>(nCells).fill(0);
  const refreshWeights = () => {
    const cov = new Array<number>(regionIds.length).fill(0);
    for (let i = 0; i < nCells; i++) cov[cellRegion[i]] += demand[i] * (1 - uncovered[i]);
    const boost = regionIds.map((rid, r) => {
      const f = floor.get(rid) ?? 0;
      if (f <= 0 || regionDemand[r] <= 0) return 1;
      const frac = cov[r] / regionDemand[r];
      return 1 + EQUITY_BETA * Math.max(0, f - frac) / f;
    });
    for (let i = 0; i < nCells; i++) gainW[i] = demand[i] * boost[cellRegion[i]];
  };

  const blockGain = (j: number, type: string, b: number) =>
    edges[j].reduce((acc, e) => {
      const { p } = kernel(j, type, e);
      return acc + gainW[e.cell] * uncovered[e.cell] * (1 - Math.pow(1 - p, b));
    }, 0);

  const place = (j: number, type: string) => {
    for (const e of edges[j]) {
      const { p, t } = kernel(j, type, e);
      if (p > 0) uncovered[e.cell] *= 1 - p;
      if (t < bestT[e.cell]) bestT[e.cell] = t;
    }
    unitsAtPb[j] += 1;
    const r = regionOf(inst.base_points[j].pb_id);
    unitsInRegion.set(r, (unitsInRegion.get(r) ?? 0) + 1);
  };

  const pBusy = (req.busy_units ?? []).length;
  const poolCap = hasPool ? Object.values(pool).reduce((a, b) => a + b, 0) : Infinity;
  const availCap = Math.min(req.p_max - pBusy, poolCap);

  interface Cand { j: number; type: string; block: number; gain: number }
  const cands: Cand[] = [];
  refreshWeights();
  inst.base_points.forEach((pb, j) => {
    const b = Math.max(1, pb.min_paired_units);
    for (const type of pb.allowed_unit_types) {
      const g = blockGain(j, type, b);
      if (g > 0) cands.push({ j, type, block: b, gain: g });
    }
  });

  const curvePts: { p: number; sol: [number, string][] }[] = [];
  const placements: [number, string][] = [];
  let used = 0;
  if (pBusy > 0) curvePts.push({ p: pBusy, sol: [] });

  while (used < availCap) {
    refreshWeights();
    let best: Cand | null = null;
    for (const c of cands) {
      c.gain = blockGain(c.j, c.type, c.block);
      // score per unit consumed so paired blocks compete fairly with singles
      if (!best || c.gain / c.block > best.gain / best.block) best = c;
    }
    if (!best || best.gain <= 1e-12) break;
    if (used + best.block > availCap) break;
    const pb = inst.base_points[best.j];
    const fits =
      unitsAtPb[best.j] + best.block <= pb.max_units &&
      regionCapOk(pb.pb_id, best.block) &&
      (!hasPool || (pool[best.type] ?? 0) >= best.block);
    if (!fits) {
      const i = cands.indexOf(best);
      cands.splice(i, 1);
      continue;
    }
    for (let k = 0; k < best.block; k++) {
      place(best.j, best.type);
      placements.push([best.j, best.type]);
      if (hasPool) pool[best.type] = (pool[best.type] ?? 0) - 1;
    }
    used += best.block;
    curvePts.push({ p: pBusy + used, sol: [...placements] });
  }

  // ---- metrics per curve point (rebuilds state per P; exact) ----
  interface Metrics extends SizingPoint {
    regionCov: number[];
    respByRegion: number[];
  }
  const metricsAt = (sol: [number, string][]): Metrics => {
    const unc = new Array<number>(nCells).fill(1);
    const bt = new Array<number>(nCells).fill(T_PEN);
    for (const [j, type] of sol) {
      for (const e of edges[j]) {
        const { p, t } = kernel(j, type, e);
        if (p > 0) unc[e.cell] *= 1 - p;
        if (t < bt[e.cell]) bt[e.cell] = t;
      }
    }
    let uncovered = 0, respNum = 0;
    const regionCov = regionDemand.map(() => 0);
    const regionNum = regionDemand.map(() => 0);
    for (let i = 0; i < nCells; i++) {
      uncovered += demand[i] * unc[i];
      respNum += demand[i] * Math.min(bt[i], T_PEN);
      const r = regionIx.get(inst.microzones[i].region_id)!;
      regionCov[r] += demand[i] * (1 - unc[i]);
      regionNum[r] += demand[i] * Math.min(bt[i], T_PEN);
    }
    const pct = totalDemand > 0 ? 100 * (1 - uncovered / totalDemand) : 0;
    const worstCov = regionIds.length
      ? Math.min(...regionCov.map((c, r) => (regionDemand[r] > 0 ? 100 * c / regionDemand[r] : 100)))
      : 100;
    const floorsMet = regionIds.every((rid, r) =>
      (regionDemand[r] > 0 ? regionCov[r] / regionDemand[r] : 1) >= (floor.get(rid) ?? 0) - 1e-9);
    const meanResp = totalDemand > 0 ? respNum / totalDemand : T_PEN;
    const meanRespByRegion = regionNum.map((n, r) => (regionDemand[r] > 0 ? n / regionDemand[r] : T_PEN));
    const sla = pct >= slaCov && meanResp <= slaResp && floorsMet;
    return {
      p: 0, pct_risk_covered: round3(pct), marginal_risk_gain_pct: 0,
      mean_response_time_min: round3(meanResp),
      worst_region_coverage_pct: round3(worstCov),
      equity_floors_met: floorsMet, sla_met: sla,
      regionCov, respByRegion: meanRespByRegion,
    };
  };

  const sizing: Metrics[] = [];
  let prevPct = 0;
  for (const cp of curvePts) {
    const m = metricsAt(cp.sol);
    m.p = cp.p;
    m.marginal_risk_gain_pct = round3(m.pct_risk_covered - prevPct);
    prevPct = m.pct_risk_covered;
    sizing.push(m);
  }

  // ---- SLA gate + elbow (2-step window) ----
  const slaPoint = sizing.find((s) => s.sla_met);
  let elbow = req.p_max;
  for (const s of sizing) {
    if (s.p <= pBusy) continue;
    const next = sizing.find((x) => x.p === Math.min(s.p + 2, req.p_max));
    if (!next || next.p === s.p) break;
    if ((next.pct_risk_covered - s.pct_risk_covered) / (next.p - s.p) < epsElbow) {
      elbow = s.p; break;
    }
  }
  const recommended = slaPoint ? slaPoint.p : Math.min(elbow, req.p_max);
  const basis = slaPoint ? "sla_target_met" : "diminishing_returns_elbow";

  const recIdx = curvePts.findIndex((c) => c.p === recommended);
  const recSol = recIdx >= 0 ? curvePts[recIdx].sol : (curvePts.at(-1)?.sol ?? []);
  const recMetrics = recIdx >= 0 ? sizing[recIdx] : sizing.at(-1);
  const recRegionCov = recMetrics?.regionCov ?? null;
  const recRegionResp = recMetrics?.respByRegion ?? null;

  const perRegion: RegionStats[] = regionIds.map((rid, r) => {
    const cov = recRegionCov && regionDemand[r] > 0 ? 100 * recRegionCov[r] / regionDemand[r] : (regionDemand[r] > 0 ? 0 : 100);
    const f = floor.get(rid) ?? 0;
    return {
      region_id: rid,
      coverage_pct: round3(cov),
      floor_pct: round3(100 * f),
      mean_response_min: round3(recRegionResp ? recRegionResp[r] : T_PEN),
      floor_met: cov + 1e-9 >= 100 * f,
    };
  });

  const counts = new Map<string, number>();
  for (const [, type] of recSol) counts.set(type, (counts.get(type) ?? 0) + 1);
  const typeBreakdown = [...counts.entries()].map(([t, n]) => `${n} ${unitTypeLabel(t)}`).join(", ");
  const banner = slaPoint
    ? `Frota ideal recomendada para este turno: ${recommended} unidades (${recSol.length} em Pontos-Base` +
      `${pBusy ? ` + ${pBusy} já comprometidas` : ""}; cobre ${recMetrics?.pct_risk_covered.toFixed(1)}% do risco ponderado ` +
      `com tempo médio de resposta de ${recMetrics?.mean_response_time_min.toFixed(1)} min; composição: ${typeBreakdown}).`
    : `Não foi possível atingir o SLA com p_max=${req.p_max}: a melhor frota encontrada, com ${recommended} unidades, cobre ` +
      `${recMetrics?.pct_risk_covered.toFixed(1)}% do risco ponderado, com tempo médio de resposta de ${recMetrics?.mean_response_time_min.toFixed(1)} min ` +
      `(recomendação pelo cotovelo de ganhos decrescentes; composição: ${typeBreakdown}).`;

  const assignments = recSol.map(([j, type], i) => ({
    unit_id: `U-${String(i + 1).padStart(3, "0")}`,
    unit_type: type,
    pb_id: inst.base_points[j].pb_id,
  }));

  return {
    schema: 1,
    recommended_p: recommended,
    recommendation_basis: basis,
    elbow_p: elbow,
    summary_banner: banner,
    sizing_curve: sizing.map(({ regionCov: _r, respByRegion: _x, ...s }) => s),
    recommended_allocation: { p: recommended, assignments, per_region: perRegion },
    meta: { algo: "local_greedy (demonstração local no navegador)", seed: req.solver?.seed ?? 1, elapsed_ms: Math.round(performance.now() - t0) },
  } as PlanResponse;
}

function round3(v: number): number {
  return Math.round(v * 1000) / 1000;
}

// Client-side per-cell coverage for the map: applies assigned units' kernels
// over the sparse travel pairs and records each cell's argmax contributor.
// `meta` is the plan response meta: the Rust solver reports the reach scale it
// applied (fleet-dependent reach) and the per-cell coverage it computed, so the
// map shows the solver's numbers instead of re-deriving them.
export function cellCoverage(
  inst: Instance,
  assignments: { unit_type: string; pb_id: number }[],
  meta?: Record<string, unknown>,
) {
  const scale = typeof meta?.reach_scale === "number" && meta.reach_scale > 0 ? meta.reach_scale : 1;
  const solverCoverage = Array.isArray(meta?.cell_coverage) && meta.cell_coverage.length === inst.microzones.length
    ? (meta.cell_coverage as number[])
    : null;
  const specOf = new Map(inst.unit_catalog.map((u) => [u.unit_type, u]));
  const pbIdx = new Map(inst.base_points.map((p, j) => [p.pb_id, j]));
  const cellIdx = new Map(inst.microzones.map((c, i) => [c.cell_id, i]));
  const unc = new Array<number>(inst.microzones.length).fill(1);
  const bestP = new Array<number>(inst.microzones.length).fill(0);
  const bestPb = new Array<number>(inst.microzones.length).fill(-1);
  const bestT = new Array<number>(inst.microzones.length).fill(Infinity);
  const pbEdges = new Map<string, { i: number; p: number; t: number }[]>();

  for (const a of assignments) {
    const j = pbIdx.get(a.pb_id);
    const u = specOf.get(a.unit_type);
    if (j === undefined || !u) continue;
    const key = `${j}:${a.unit_type}`;
    let list = pbEdges.get(key);
    if (!list) {
      list = [];
      for (const tp of inst.travel_pb_to_cell) {
        if (tp.pb_id !== a.pb_id) continue;
        const i = cellIdx.get(tp.cell_id);
        if (i === undefined) continue;
        const t = a.unit_type === "MotoPatrol" ? tp.moto_minutes : tp.car_minutes;
        if (t > u.t_cutoff_min * scale) continue;
        const tier = inst.microzones[i].zone_tier;
        if (tp.perimeter_factor >= 1 && !u.allowed_zone_tiers.includes(tier)) continue;
        const p = u.p_max * tp.perimeter_factor / (1 + Math.exp((u.kappa / scale) * (t - u.tau_sla_min * scale)));
        if (p > 0) list.push({ i, p, t });
      }
      pbEdges.set(key, list);
    }
    for (const e of list) {
      unc[e.i] *= 1 - e.p;
      if (e.p > bestP[e.i]) { bestP[e.i] = e.p; bestPb[e.i] = a.pb_id; }
      if (e.t < bestT[e.i]) bestT[e.i] = e.t;
    }
  }
  if (solverCoverage) {
    for (let i = 0; i < unc.length; i++) unc[i] = 1 - Math.min(1, Math.max(0, solverCoverage[i]));
  }
  return { uncovered: unc, bestPb, bestT, bestP };
}

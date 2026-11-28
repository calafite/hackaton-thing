import { useMemo } from "react";
import type { Instance, PlanRequest, PlanResponse, UnitSpec } from "../types";
import { checkInstance } from "../schemaCheck";

export interface SolverForm {
  preset: string;
  pMax: number;
  seed: number;
  budgetMs: number;
  pool: Record<string, number>;
  usePool: boolean;
  slaCov: string;
  slaResp: string;
  slaElbow: string;
  useLocal: boolean;
}

export const DEFAULT_FORM: SolverForm = {
  preset: "balanced",
  pMax: 30,
  seed: 1,
  budgetMs: 80,
  pool: {},
  usePool: false,
  slaCov: "",
  slaResp: "",
  slaElbow: "",
  useLocal: false,
};

interface Props {
  form: SolverForm;
  setForm: (f: SolverForm) => void;
  instance: Instance | null;
  instanceName: string;
  instanceSource: string;
  onPickExample: (name: string) => void;
  onUpload: (file: File) => void;
  onRun: () => void;
  running: boolean;
  backendUp: boolean | null;
  backendRefs: string[];
  onPickRef: (ref: string) => void;
  plan: PlanResponse | null;
  runError: string | null;
}

const EXAMPLES = ["instance.small.json", "instance.night.small.json"];

export function buildRequest(form: SolverForm, inst: Instance, instName: string): PlanRequest {
  const req: PlanRequest = {
    schema: 1,
    preset: form.preset,
    p_max: form.pMax,
    solver: { seed: form.seed, budget_ms: form.budgetMs },
    instance: inst,
  };
  if (instName.startsWith("ref:")) {
    delete req.instance;
    req.instance_ref = instName.slice(4);
  }
  if (form.usePool) {
    const pool = Object.fromEntries(
      inst.unit_catalog.map((u) => [u.unit_type, form.pool[u.unit_type] ?? 0]),
    );
    if (Object.values(pool).some((v) => v > 0)) req.fleet_pool = pool;
  }
  const sla: Record<string, number> = {};
  if (form.slaCov !== "") sla.min_coverage_pct = parseFloat(form.slaCov);
  if (form.slaResp !== "") sla.max_mean_response_min = parseFloat(form.slaResp);
  if (form.slaElbow !== "") sla.elbow_min_marginal_gain_pct = parseFloat(form.slaElbow);
  if (Object.keys(sla).length) req.sla = sla;
  return req;
}

export function totalCost(inst: Instance, plan: PlanResponse): number {
  const cost = new Map(inst.unit_catalog.map((u: UnitSpec) => [u.unit_type, u.unit_cost]));
  return plan.recommended_allocation.assignments.reduce((s, a) => s + (cost.get(a.unit_type) ?? 0), 0);
}

export function LeftPanel(p: Props) {
  const { form, setForm } = p;
  const instCheck = useMemo(() => (p.instance ? checkInstance(p.instance) : null), [p.instance]);
  const rec = p.plan?.sizing_curve.find((s) => s.p === p.plan?.recommended_p);
  const typeCounts = useMemo(() => {
    const m = new Map<string, number>();
    p.plan?.recommended_allocation.assignments.forEach((a) => m.set(a.unit_type, (m.get(a.unit_type) ?? 0) + 1));
    return [...m.entries()];
  }, [p.plan]);
  const cost = p.instance && p.plan ? totalCost(p.instance, p.plan) : null;

  return (
    <aside className="panel left">
      <h1 className="app-title">PatrolOpt</h1>
      <p className="subtitle">patrol coverage planner</p>

      <section>
        <h2>Instance</h2>
        <div className="row">
          <select value={p.instanceSource} onChange={(e) => p.onPickExample(e.target.value)}>
            <option value="">— bundled examples —</option>
            {EXAMPLES.map((n) => <option key={n} value={n}>{n}</option>)}
            {p.backendRefs.map((r) => <option key={r} value={`ref:${r}`}>backend: {r}</option>)}
          </select>
        </div>
        <label className="file-drop">
          <input type="file" accept=".json,application/json" style={{ display: "none" }}
            onChange={(e) => e.target.files?.[0] && p.onUpload(e.target.files[0])} />
          <span>⬆ upload instance.json</span>
        </label>
        {p.instance && (
          <div className={`inst-card ${instCheck && !instCheck.ok ? "bad" : ""}`}>
            <b>{p.instanceName}</b>
            <div className="kv"><span>cells</span><span>{p.instance.microzones.length.toLocaleString()}</span></div>
            <div className="kv"><span>base points</span><span>{p.instance.base_points.length.toLocaleString()}</span></div>
            <div className="kv"><span>regions</span><span>{p.instance.regions.length}</span></div>
            <div className="kv"><span>travel pairs</span><span>{p.instance.travel_pb_to_cell.length.toLocaleString()}</span></div>
            {instCheck && !instCheck.ok && <div className="err">{instCheck.errors[0]}</div>}
            {instCheck?.warnings.slice(0, 2).map((w) => <div key={w} className="warn">⚠ {w}</div>)}
          </div>
        )}
      </section>

      <section>
        <h2>Solver</h2>
        <div className="kv-status">
          <span className={`dot ${p.backendUp === null ? "" : p.backendUp ? "ok" : "bad"}`} />
          {p.backendUp === null ? "backend: checking…" : p.backendUp ? "backend: rust solver" : "backend: offline — local dev solver"}
        </div>
        <div className="row"><label>Preset</label>
          <select value={form.preset} onChange={(e) => setForm({ ...form, preset: e.target.value })}>
            <option value="stable_low_move">stable_low_move</option>
            <option value="balanced">balanced</option>
            <option value="max_response">max_response</option>
          </select>
        </div>
        <div className="row"><label>Max fleet p_max</label>
          <input type="number" min={1} max={200} value={form.pMax}
            onChange={(e) => setForm({ ...form, pMax: Math.max(1, +e.target.value || 1) })} /></div>
        <div className="row"><label>Seed</label>
          <input type="number" value={form.seed} onChange={(e) => setForm({ ...form, seed: +e.target.value || 0 })} /></div>
        <div className="row"><label>Budget (ms)</label>
          <input type="number" min={1} value={form.budgetMs}
            onChange={(e) => setForm({ ...form, budgetMs: Math.max(1, +e.target.value || 1) })} /></div>

        <details>
          <summary>Fleet pool &amp; SLA overrides</summary>
          <div className="row">
            <label><input type="checkbox" checked={form.usePool}
              onChange={(e) => setForm({ ...form, usePool: e.target.checked })} /> cap fleet per type</label>
          </div>
          {form.usePool && p.instance?.unit_catalog.map((u) => (
            <div className="row" key={u.unit_type}>
              <label>{u.unit_type}</label>
              <input type="number" min={0} value={form.pool[u.unit_type] ?? 0}
                onChange={(e) => setForm({ ...form, pool: { ...form.pool, [u.unit_type]: Math.max(0, +e.target.value || 0) } })} />
            </div>
          ))}
          <div className="row"><label>min coverage %</label>
            <input placeholder="preset default" value={form.slaCov} onChange={(e) => setForm({ ...form, slaCov: e.target.value })} /></div>
          <div className="row"><label>max mean resp. min</label>
            <input placeholder="preset default" value={form.slaResp} onChange={(e) => setForm({ ...form, slaResp: e.target.value })} /></div>
          <div className="row"><label>elbow ε %/unit</label>
            <input placeholder="preset default" value={form.slaElbow} onChange={(e) => setForm({ ...form, slaElbow: e.target.value })} /></div>
        </details>

        <div className="row">
          <label><input type="checkbox" checked={form.useLocal}
            onChange={(e) => setForm({ ...form, useLocal: e.target.checked })} /> force local dev solver</label>
        </div>

        <button className="run" disabled={!p.instance || p.running} onClick={p.onRun}>
          {p.running ? "solving…" : "▶ Run plan"}
        </button>
        {p.runError && <div className="err">{p.runError}</div>}
      </section>

      {p.plan && (
        <section className="results">
          <h2>Solution</h2>
          <div className="banner">{p.plan.summary_banner}</div>
          <div className="kv"><span>recommended fleet</span><b>{p.plan.recommended_p} units</b></div>
          <div className="kv"><span>placement units</span><b>{p.plan.recommended_allocation.assignments.length}</b></div>
          {typeCounts.map(([t, n]) => <div className="kv" key={t}><span>{t}</span><b>{n}</b></div>)}
          <div className="kv"><span>estimated cost</span><b>{cost?.toFixed(1)} cost units</b></div>
          <div className="kv"><span>weighted risk covered</span><b>{rec?.pct_risk_covered.toFixed(1)}%</b></div>
          <div className="kv"><span>mean response</span><b>{rec?.mean_response_time_min.toFixed(1)} min</b></div>
          <div className="kv"><span>worst-region coverage</span><b>{rec?.worst_region_coverage_pct.toFixed(1)}%</b></div>
          <div className="kv"><span>equity floors</span><b>{rec?.equity_floors_met ? "met" : "unmet"}</b></div>
          <div className="kv"><span>basis</span><b>{p.plan.recommendation_basis}</b></div>
          <div className="kv"><span>algo</span><b>{p.plan.meta.algo} · {p.plan.meta.elapsed_ms} ms</b></div>
        </section>
      )}
    </aside>
  );
}

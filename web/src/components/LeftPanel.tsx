import { useMemo } from "react";
import type { Instance, PlanRequest, PlanResponse, UnitSpec } from "../types";
import { checkInstance } from "../schemaCheck";

export interface SolverForm {
  preset: string;
  seed: number;
  budgetMs: number;
  pool: Record<string, number>;
  slaCov: string;
  slaResp: string;
  slaElbow: string;
  useLocal: boolean;
}

export const DEFAULT_FORM: SolverForm = {
  preset: "balanced",
  seed: 1,
  budgetMs: 80,
  pool: {},
  slaCov: "",
  slaResp: "",
  slaElbow: "",
  useLocal: false,
};

interface Props {
  form: SolverForm;
  setForm: (f: SolverForm | ((f: SolverForm) => SolverForm)) => void;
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

const FLEET_LABEL: Record<string, string> = { StandardPatrol: "Standard patrol cars", MotoPatrol: "Motorcycle patrols", TacticalUnit: "Tactical teams" };
const TYPE_LABEL: Record<string, string> = { StandardPatrol: "standard", MotoPatrol: "motorcycle", TacticalUnit: "tactical" };

// Vehicles of each type the user says exist for this shift (catalog types only).
export function fleetPool(form: SolverForm, inst: Instance): Record<string, number> {
  return Object.fromEntries(inst.unit_catalog.map((u) => [u.unit_type, form.pool[u.unit_type] ?? 0]));
}

export function fleetTotal(form: SolverForm, inst: Instance): number {
  return Object.values(fleetPool(form, inst)).reduce((a, b) => a + b, 0);
}

export function buildRequest(form: SolverForm, inst: Instance, instName: string): PlanRequest {
  const req: PlanRequest = {
    schema: 1,
    preset: form.preset,
    p_max: Math.max(1, fleetTotal(form, inst)),
    solver: { seed: form.seed, budget_ms: form.budgetMs },
    instance: inst,
  };
  if (instName.startsWith("ref:")) {
    delete req.instance;
    req.instance_ref = instName.slice(4);
  }
  req.fleet_pool = fleetPool(form, inst);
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
      <h1 className="app-title">Yama</h1>
      <p className="subtitle">Plan patrols. Understand the trade-offs.</p>

      <section>
        <h2>1. Choose your city data</h2><p className="help">Start with a São Paulo sample, or upload a prepared JSON dataset. A dataset contains areas to protect, possible patrol locations, and travel times.</p>
        <div className="row">
          <select value={p.instanceSource} onChange={(e) => p.onPickExample(e.target.value)}>
            <option value="">Choose a sample to get started</option>
            {EXAMPLES.map((n) => <option key={n} value={n}>{n.includes("night") ? "São Paulo · night sample" : "São Paulo · all-day sample"}</option>)}
            {p.backendRefs.map((r) => <option key={r} value={`ref:${r}`}>backend: {r}</option>)}
          </select>
        </div>
        <label className="file-drop">
          <input type="file" accept=".json,application/json" style={{ display: "none" }}
            onChange={(e) => e.target.files?.[0] && p.onUpload(e.target.files[0])} />
          <span>Upload your own dataset (.json)</span>
        </label>
        {p.instance && (
          <div className={`inst-card ${instCheck && !instCheck.ok ? "bad" : ""}`}>
            <b>{p.instanceName}</b>
            <div className="kv"><span>Small areas to protect</span><span>{p.instance.microzones.length.toLocaleString()}</span></div>
            {p.instance.unit_catalog.some((u) => u.available_units != null) && <div className="kv"><span>Vehicles available</span><span>{p.instance.unit_catalog.map((u) => `${u.available_units ?? 0} ${TYPE_LABEL[u.unit_type] ?? u.unit_type}`).join(" · ")}</span></div>}
            <div className="kv"><span>Possible patrol locations</span><span>{p.instance.base_points.length.toLocaleString()}</span></div>
            <div className="kv"><span>Districts</span><span>{p.instance.regions.length}</span></div>
            <div className="kv"><span>Travel-time connections</span><span>{p.instance.travel_pb_to_cell.length.toLocaleString()}</span></div>
            {instCheck && !instCheck.ok && <div className="err">{instCheck.errors[0]}</div>}
            {instCheck?.warnings.slice(0, 2).map((w) => <div key={w} className="warn">⚠ {w}</div>)}
          </div>
        )}
      </section>

      <section>
        <h2>2. Set your priorities</h2>
        <div className="kv-status">
          <span className={`dot ${p.backendUp === null ? "" : p.backendUp ? "ok" : "bad"}`} />
          {p.backendUp === null ? "Checking planning service…" : p.backendUp ? "Rust planning service connected" : "Demo mode · Rust service unavailable"}
        </div>
        <div className="row"><label>Planning profile</label>
          <select value={form.preset} onChange={(e) => setForm({ ...form, preset: e.target.value })}>
            <option value="stable_low_move">Steady coverage</option>
            <option value="balanced">Balanced</option>
            <option value="max_response">Faster response</option>
          </select>
        </div>
        <p className="help">{form.preset === "balanced" ? "Balanced aims for 85% risk coverage and a 5-minute average response, while checking district minimums." : form.preset === "max_response" ? "Faster response raises the target to 90% coverage and a 4.2-minute average response." : "Steady coverage uses an 80% coverage target and a 6-minute average response."} Targets are goals, not guarantees.</p>
        <h3>Vehicles available for this shift</h3>
        {p.instance ? p.instance.unit_catalog.map((u) => (
          <div className="row" key={u.unit_type}>
            <label>{FLEET_LABEL[u.unit_type] ?? u.unit_type}</label>
            <input type="number" min={0} max={999} value={form.pool[u.unit_type] ?? 0}
              onChange={(e) => setForm({ ...form, pool: { ...form.pool, [u.unit_type]: Math.max(0, Math.floor(+e.target.value || 0)) } })} />
          </div>
        )) : <p className="help">Choose a dataset first to set how many vehicles of each type you have.</p>}
        {p.instance && <div className="kv"><span>Total vehicles</span><b>{fleetTotal(form, p.instance)}</b></div>}
        <p className="help">Set the maximum of each vehicle type you really have. They start from what the dataset declares. The planner never uses more of a type than its limit, and uses all of them while they still add coverage. Tactical teams enter high-risk areas only in pairs, so an odd one may stay unplaced.</p><details><summary>Advanced settings</summary><div className="row"><label>Repeatability seed</label>
          <input type="number" value={form.seed} onChange={(e) => setForm({ ...form, seed: +e.target.value || 0 })} /></div>
        <div className="row"><label>Search time (milliseconds)</label>
          <input type="number" min={1} value={form.budgetMs}
            onChange={(e) => setForm({ ...form, budgetMs: Math.max(1, +e.target.value || 1) })} /></div>

        <details>
          <summary>Service targets</summary>
          <div className="row"><label>Target risk coverage (%)</label>
            <input placeholder="preset default" value={form.slaCov} onChange={(e) => setForm({ ...form, slaCov: e.target.value })} /></div>
          <div className="row"><label>Target average response (min)</label>
            <input placeholder="preset default" value={form.slaResp} onChange={(e) => setForm({ ...form, slaResp: e.target.value })} /></div>
          <div className="row"><label>Minimum extra coverage per unit (%)</label>
            <input placeholder="preset default" value={form.slaElbow} onChange={(e) => setForm({ ...form, slaElbow: e.target.value })} /></div>
        </details>

        <div className="row">
          <label><input type="checkbox" checked={form.useLocal}
            onChange={(e) => setForm({ ...form, useLocal: e.target.checked })} /> Use browser demo instead of Rust service</label>
        </div>

        </details>
        <button className="run" disabled={!p.instance || p.running || fleetTotal(form, p.instance) === 0} onClick={p.onRun}>
          {p.running ? "Preparing your plan…" : "Create patrol plan"}
        </button>
        {p.runError && <div className="err">{p.runError}</div>}
      </section>

      {p.plan && (
        <section className="results">
          <h2>3. What your plan means</h2>
          {p.plan.meta.algo.includes("local") && <p className="demo-notice">Browser demo result — useful for exploring the interface, not an operational recommendation from the Rust solver.</p>}
          <div className="result-hero"><strong>{p.plan.recommended_p}</strong><span>{p.plan.recommendation_basis === "full_fleet_deployed" ? "units deployed — the whole available fleet" : p.plan.recommendation_basis === "coverage_saturated" ? "units deployed — more would not add coverage" : "units suggested for this shift"}</span></div>
          <p className="help">{p.plan.recommendation_basis === "full_fleet_deployed"
            ? `Every available vehicle is placed, because each one still covers demand that would otherwise be left open. ${rec?.sla_met ? "All service targets are met." : "Even so, not every service target is met."} Returns start to diminish at ${p.plan.elbow_p} units.`
            : p.plan.recommendation_basis === "coverage_saturated"
            ? "Some vehicles are left unplaced: no remaining location would add coverage, or the per-site and per-district limits and pairing rules block them."
            : p.plan.recommendation_basis === "sla_target_met"
            ? "This is the smallest fleet in the tested plans that meets the coverage, response-time and district targets."
            : "The planner suggests stopping here because adding more units gives smaller coverage gains. This plan does not meet every service target; it is not proof of an optimal allocation."}</p>
          <div className="metric-card"><b>{rec?.pct_risk_covered.toFixed(1)}% modeled risk coverage</b><p>How much of the dataset’s weighted demand is covered by the response model. This is not the share of land covered or a prediction of crimes prevented.</p></div>
          <div className="metric-card"><b>{rec?.mean_response_time_min.toFixed(1)} min average modeled response</b><p>A demand-weighted estimate, not a guaranteed arrival time. Unreached areas receive a penalty in this average.</p></div>
          <div className="metric-card"><b>{cost?.toFixed(1)} relative cost points</b><p>Sum of the assigned unit costs in your dataset. These are comparison points, not reais or a monetary budget.</p></div>
          <div className="metric-card"><b>{rec?.equity_floors_met ? "Every district meets its minimum" : "Some districts need more coverage"}</b><p>The least-covered district has {rec?.worst_region_coverage_pct.toFixed(1)}% coverage. A strong citywide average can still leave local gaps.</p></div>
          <h3>Teams placed on the map</h3>
          {typeCounts.map(([t, n]) => <div className="kv" key={t}><span>{({ StandardPatrol: "Standard patrol", MotoPatrol: "Motorcycle patrol", TacticalUnit: "Tactical team" } as Record<string, string>)[t] ?? t}</span><b>{n}</b></div>)}
          <details><summary>District-by-district breakdown</summary><p className="help">Coverage compared with each district’s minimum target.</p>
            {p.plan.recommended_allocation.per_region.map((r) => <div className="district-row" key={r.region_id}><b>{p.instance?.regions.find((x) => x.region_id === r.region_id)?.name ?? r.region_id}</b><span>{r.coverage_pct.toFixed(1)}% covered · target {r.floor_pct.toFixed(0)}%</span><span className={r.floor_met ? "positive" : "warn"}>{r.floor_met ? "Target met" : "Below target"}</span></div>)}
          </details>
          <details><summary>Technical result details</summary><p className="help">{p.plan.summary_banner}</p><div className="kv"><span>Method</span><b>{p.plan.meta.algo}</b></div><div className="kv"><span>Calculation time</span><b>{p.plan.meta.elapsed_ms} ms</b></div></details>
        </section>
      )}
    </aside>
  );
}

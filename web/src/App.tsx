import { useCallback, useEffect, useState } from "react";
import type { Instance, PlanResponse } from "./types";
import { fetchInstance, healthCheck, listInstances, postPlan } from "./api";
import { solveLocal } from "./localSolver";
import { checkInstance } from "./schemaCheck";
import { LeftPanel, DEFAULT_FORM, buildRequest } from "./components/LeftPanel";
import { MapView } from "./components/MapView";
import { ChatPanel } from "./components/ChatPanel";
import { CurveChart } from "./components/CurveChart";

export default function App() {
  const [form, setForm] = useState(DEFAULT_FORM);
  const [instance, setInstance] = useState<Instance | null>(null);
  const [instName, setInstName] = useState("");
  const [instSource, setInstSource] = useState("");
  const [plan, setPlan] = useState<PlanResponse | null>(null);
  const [running, setRunning] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [backendUp, setBackendUp] = useState<boolean | null>(null);
  const [backendRefs, setBackendRefs] = useState<string[]>([]);
  const [showRoutes, setShowRoutes] = useState(true);
  const [showCells] = useState(true);
  const [maxRoutes] = useState(2000);

  useEffect(() => {
    healthCheck().then(async (ok) => {
      setBackendUp(ok);
      if (ok) {
        try { setBackendRefs(await listInstances()); } catch { /* list is optional */ }
      }
    });
  }, []);

  const loadInstance = useCallback((inst: Instance, name: string, source: string) => {
    setInstance(inst);
    // Per-type fleet starts from what the dataset declares; undeclared types start at 10.
    const declared = inst.unit_catalog.some((u) => u.available_units != null);
    setForm((f) => ({
      ...f,
      pool: Object.fromEntries(inst.unit_catalog.map((u) => [u.unit_type, declared ? (u.available_units ?? 0) : 10])),
    }));
    setInstName(name);
    setInstSource(source);
    setPlan(null);
    setRunError(null);
  }, []);

  const pickExample = useCallback(async (sel: string) => {
    if (!sel) return;
    setRunError(null);
    try {
      if (sel.startsWith("ref:")) {
        const inst = await fetchInstance(sel.slice(4));
        loadInstance(inst, sel.slice(4), sel);
      } else {
        const res = await fetch(`/examples/${sel}`);
        if (!res.ok) throw new Error(`${res.status}`);
        loadInstance((await res.json()) as Instance, sel, sel);
      }
    } catch (e) {
      setRunError(`failed to load instance: ${(e as Error).message}`);
    }
  }, [loadInstance]);

  const upload = useCallback(async (file: File) => {
    setRunError(null);
    try {
      const raw = JSON.parse(await file.text()) as unknown;
      const check = checkInstance(raw);
      if (!check.ok) {
        setRunError(`invalid instance — ${check.errors[0]}${check.errors.length > 1 ? ` (+${check.errors.length - 1} more; ask the assistant)` : ""}`);
        return;
      }
      loadInstance(raw as Instance, file.name, file.name);
    } catch (e) {
      setRunError(`cannot parse ${file.name}: ${(e as Error).message}`);
    }
  }, [loadInstance]);

  const run = useCallback(async () => {
    if (!instance) return;
    setRunning(true);
    setRunError(null);
    const req = buildRequest(form, instance, instSource);
    try {
      if (form.useLocal || backendUp === false) {
        setPlan(solveLocal(instance, req));
      } else {
        setPlan(await postPlan(req));
      }
    } catch (e) {
      // backend went away mid-run — degrade to the local solver, loudly
      try {
        const p = solveLocal(instance, req);
        setPlan(p);
        setBackendUp(false);
      } catch {
        setRunError(`solve failed: ${(e as Error).message}`);
      }
    } finally {
      setRunning(false);
    }
  }, [instance, instSource, form, backendUp]);

  return (
    <div className="shell">
      <LeftPanel
        form={form} setForm={setForm}
        instance={instance} instanceName={instName} instanceSource={instSource}
        onPickExample={pickExample} onUpload={upload}
        onRun={run} running={running} runError={runError}
        backendUp={backendUp} backendRefs={backendRefs} onPickRef={pickExample}
        plan={plan}
      />
      <main className="center">
        <MapView instance={instance} plan={plan} showRoutes={showRoutes} showCells={showCells} maxRoutes={maxRoutes} />
        <div className="map-guide"><b>{instance ? "Your patrol planning map" : "Start with a sample on the left"}</b><p>{plan ? "Bright mint dots show higher modeled coverage; dim dots show gaps. Larger colored markers are assigned teams. Click any dot for details." : "Choose a dataset, set your available units, then create a plan. Small dots are areas to protect; gray markers are possible patrol locations."}</p><span>Teams: green = standard · cyan = motorcycle · purple = tactical</span></div>
        <div className="map-overlay">
          <label><input type="checkbox" checked={showRoutes} onChange={(e) => setShowRoutes(e.target.checked)} /> Show response links</label>
          <p className="help">Lines connect teams to areas they can serve. They are not road routes or relocation directions.</p>
          {plan && <p className="help"><b>Do more teams help?</b> The curve shows coverage as units are added. Where it flattens, extra teams add less coverage. The dashed marker shows the suggested fleet.</p>}
          {plan && (
            <CurveChart curve={plan.sizing_curve} recommended={plan.recommended_p} elbow={plan.elbow_p} />
          )}
        </div>
      </main>
      <ChatPanel instance={instance} plan={plan} />
    </div>
  );
}

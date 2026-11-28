import { useCallback, useEffect, useState } from "react";
import type { Instance, PlanResponse } from "./types";
import { buildResultExport, downloadJson, resultFilename, type ExportedRequest } from "./exportResult";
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
  // Request that produced `plan`, kept so an export describes the run even if the form changed since.
  const [planRequest, setPlanRequest] = useState<ExportedRequest | null>(null);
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
        loadInstance(
          (await res.json()) as Instance,
          sel.includes("night") ? "São Paulo · amostra noturna" : "São Paulo · amostra dia todo",
          sel,
        );
      }
    } catch (e) {
      setRunError(`Falha ao carregar a instância: ${(e as Error).message}`);
    }
  }, [loadInstance]);

  const upload = useCallback(async (file: File) => {
    setRunError(null);
    try {
      const raw = JSON.parse(await file.text()) as unknown;
      const check = checkInstance(raw);
      if (!check.ok) {
        setRunError(`Instância inválida — ${check.errors[0]}${check.errors.length > 1 ? ` (+${check.errors.length - 1} erros; consulte o assistente)` : ""}`);
        return;
      }
      loadInstance(raw as Instance, file.name, file.name);
    } catch (e) {
      setRunError(`Não foi possível interpretar ${file.name}: ${(e as Error).message}`);
    }
  }, [loadInstance]);

  const run = useCallback(async () => {
    if (!instance) return;
    setRunning(true);
    setRunError(null);
    const req = buildRequest(form, instance, instSource);
    try {
      const { instance: _inline, ...sent } = req;
      if (form.useLocal || backendUp === false) {
        setPlan(solveLocal(instance, req));
      } else {
        setPlan(await postPlan(req));
      }
      setPlanRequest(sent);
    } catch (e) {
      // backend went away mid-run — degrade to the local solver, loudly
      try {
        const p = solveLocal(instance, req);
        setPlan(p);
        const { instance: _inline, ...sent } = req;
        setPlanRequest(sent);
        setBackendUp(false);
      } catch {
        setRunError(`Falha ao executar o planejamento: ${(e as Error).message}`);
      }
    } finally {
      setRunning(false);
    }
  }, [instance, instSource, form, backendUp]);

  const exportResult = useCallback(() => {
    if (!instance || !plan || !planRequest) return;
    downloadJson(buildResultExport(instance, instName, planRequest, plan), resultFilename(instance));
  }, [instance, instName, plan, planRequest]);

  return (
    <div className="shell">
      <LeftPanel
        form={form} setForm={setForm}
        instance={instance} instanceName={instName} instanceSource={instSource}
        onPickExample={pickExample} onUpload={upload}
        onRun={run} running={running} runError={runError}
        backendUp={backendUp} backendRefs={backendRefs} onPickRef={pickExample}
        plan={plan} onExport={exportResult}
      />
      <main className="center">
        <MapView instance={instance} plan={plan} showRoutes={showRoutes} showCells={showCells} maxRoutes={maxRoutes} />
        <div className="map-guide"><b>{instance ? "Mapa de planejamento de patrulhamento" : "Comece com uma amostra à esquerda"}</b><p>{plan ? "Pontos verde-menta mais claros indicam maior cobertura modelada; os mais escuros mostram lacunas. Marcadores coloridos maiores representam as equipes alocadas. Clique em um ponto para ver os detalhes. Círculos com número agrupam equipes próximas; clique para aproximar." : "Escolha um conjunto de dados, defina as unidades disponíveis e crie um plano. Os pontos pequenos são áreas a proteger; os marcadores cinza indicam possíveis locais de patrulhamento."}</p><span>Equipes: verde = viatura padrão · ciano = moto · roxo = tática</span></div>
        <div className="map-overlay">
          <label><input type="checkbox" checked={showRoutes} onChange={(e) => setShowRoutes(e.target.checked)} /> Mostrar conexões de atendimento</label>
          <p className="help">As linhas conectam equipes às áreas que podem atender. Não representam rotas viárias nem direções de deslocamento.</p>
          {plan && <p className="help"><b>Mais equipes ajudam?</b> A curva mostra a cobertura conforme as unidades são adicionadas. Nos trechos mais planos, equipes extras aumentam menos a cobertura. A linha tracejada indica a frota sugerida.</p>}
          {plan && (
            <CurveChart curve={plan.sizing_curve} recommended={plan.recommended_p} elbow={plan.elbow_p} />
          )}
        </div>
      </main>
      <ChatPanel instance={instance} plan={plan} />
    </div>
  );
}

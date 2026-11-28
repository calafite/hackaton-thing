import { useMemo } from "react";
import type { Instance, PlanRequest, PlanResponse, UnitSpec } from "../types";
import { checkInstance } from "../schemaCheck";
import { planSummary, unitTypeLabel } from "../displayLabels";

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
  onExport: () => void;
  runError: string | null;
}

const EXAMPLES = ["instance.small.json", "instance.night.small.json"];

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
      <p className="subtitle">Planeje patrulhas. Entenda as escolhas e seus impactos.</p>

      <section>
        <h2>1. Escolha os dados da cidade</h2><p className="help">Comece com uma amostra de São Paulo ou envie um conjunto de dados JSON preparado. O conjunto contém áreas a proteger, possíveis locais de patrulhamento e tempos de deslocamento.</p>
        <div className="row">
          <select value={p.instanceSource} onChange={(e) => p.onPickExample(e.target.value)}>
            <option value="">Escolha uma amostra para começar</option>
            {EXAMPLES.map((n) => <option key={n} value={n}>{n.includes("night") ? "São Paulo · amostra noturna" : "São Paulo · amostra dia todo"}</option>)}
            {p.backendRefs.map((r) => <option key={r} value={`ref:${r}`}>servidor: {r}</option>)}
          </select>
        </div>
        <label className="file-drop">
          <input type="file" accept=".json,application/json" style={{ display: "none" }}
            onChange={(e) => e.target.files?.[0] && p.onUpload(e.target.files[0])} />
          <span>Envie seu próprio conjunto de dados (.json)</span>
        </label>
        {p.instance && (
          <div className={`inst-card ${instCheck && !instCheck.ok ? "bad" : ""}`}>
            <b>{p.instanceName}</b>
            <div className="kv"><span>Pequenas áreas a proteger</span><span>{p.instance.microzones.length.toLocaleString("pt-BR")}</span></div>
            {p.instance.unit_catalog.some((u) => u.available_units != null) && <div className="kv"><span>Veículos disponíveis</span><span>{p.instance.unit_catalog.map((u) => `${(u.available_units ?? 0).toLocaleString("pt-BR")} ${unitTypeLabel(u.unit_type)}`).join(" · ")}</span></div>}
            <div className="kv"><span>Possíveis locais de patrulhamento</span><span>{p.instance.base_points.length.toLocaleString("pt-BR")}</span></div>
            <div className="kv"><span>Setores</span><span>{p.instance.regions.length.toLocaleString("pt-BR")}</span></div>
            <div className="kv"><span>Conexões de tempo de deslocamento</span><span>{p.instance.travel_pb_to_cell.length.toLocaleString("pt-BR")}</span></div>
            {instCheck && !instCheck.ok && <div className="err">{instCheck.errors[0]}</div>}
            {instCheck?.warnings.slice(0, 2).map((w) => <div key={w} className="warn">⚠ {w}</div>)}
          </div>
        )}
      </section>

      <section>
        <h2>2. Defina suas prioridades</h2>
        <div className="kv-status">
          <span className={`dot ${p.backendUp === null ? "" : p.backendUp ? "ok" : "bad"}`} />
          {p.backendUp === null ? "Verificando o serviço de planejamento…" : p.backendUp ? "Serviço de planejamento Rust conectado" : "Modo de demonstração · serviço Rust indisponível"}
        </div>
        <div className="row"><label>Perfil de planejamento</label>
          <select value={form.preset} onChange={(e) => setForm({ ...form, preset: e.target.value })}>
            <option value="stable_low_move">Cobertura estável</option>
            <option value="balanced">Equilibrado</option>
            <option value="max_response">Resposta mais rápida</option>
          </select>
        </div>
        <p className="help">{form.preset === "balanced" ? "O perfil equilibrado busca 85% de cobertura de risco e tempo médio de resposta de 5 minutos, respeitando os mínimos de cada setor." : form.preset === "max_response" ? "A resposta mais rápida eleva a meta para 90% de cobertura e tempo médio de resposta de 4,2 minutos." : "A cobertura estável usa uma meta de 80% de cobertura e tempo médio de resposta de 6 minutos."} As metas são objetivos, não garantias.</p>
        <h3>Veículos disponíveis para este turno</h3>
        {p.instance ? p.instance.unit_catalog.map((u) => (
          <div className="row" key={u.unit_type}>
            <label>{unitTypeLabel(u.unit_type)}</label>
            <input type="number" min={0} max={99999} placeholder="0" value={form.pool[u.unit_type] || ""}
              onChange={(e) => setForm({ ...form, pool: { ...form.pool, [u.unit_type]: Math.max(0, Math.floor(+e.target.value || 0)) } })} />
          </div>
        )) : <p className="help">Escolha um conjunto de dados primeiro para definir quantos veículos de cada tipo estão disponíveis.</p>}
        {p.instance && <div className="kv"><span>Total de veículos</span><b>{fleetTotal(form, p.instance).toLocaleString("pt-BR")}</b></div>}
        <p className="help">Defina o limite de cada tipo de veículo para refletir a frota realmente disponível. Os valores iniciais usam as quantidades declaradas no conjunto de dados; se nenhuma quantidade estiver declarada, cada tipo começa em 10. O planejador nunca usa mais unidades de um tipo do que o limite informado e usa todas enquanto ainda aumentarem a cobertura. Em áreas de alto risco, equipes táticas só são alocadas em pares; portanto, uma quantidade ímpar pode deixar uma unidade sem alocação.</p><details><summary>Configurações avançadas</summary><div className="row"><label>Semente de reprodutibilidade</label>
          <input type="number" value={form.seed} onChange={(e) => setForm({ ...form, seed: +e.target.value || 0 })} /></div>
        <div className="row"><label>Tempo de busca (milissegundos)</label>
          <input type="number" min={1} value={form.budgetMs}
            onChange={(e) => setForm({ ...form, budgetMs: Math.max(1, +e.target.value || 1) })} /></div>

        <details>
          <summary>Metas de atendimento</summary>
          <div className="row"><label>Meta de cobertura de risco (%)</label>
            <input placeholder="padrão do perfil" value={form.slaCov} onChange={(e) => setForm({ ...form, slaCov: e.target.value })} /></div>
          <div className="row"><label>Meta de tempo médio de resposta (min)</label>
            <input placeholder="padrão do perfil" value={form.slaResp} onChange={(e) => setForm({ ...form, slaResp: e.target.value })} /></div>
          <div className="row"><label>Cobertura adicional mínima por unidade (%)</label>
            <input placeholder="padrão do perfil" value={form.slaElbow} onChange={(e) => setForm({ ...form, slaElbow: e.target.value })} /></div>
        </details>

        <div className="row">
          <label><input type="checkbox" checked={form.useLocal}
            onChange={(e) => setForm({ ...form, useLocal: e.target.checked })} /> Usar demonstração no navegador em vez do serviço Rust</label>
        </div>

        </details>
        <button className="run" disabled={!p.instance || p.running || fleetTotal(form, p.instance) === 0} onClick={p.onRun}>
          {p.running ? "Preparando seu plano…" : "Criar plano de patrulhamento"}
        </button>
        {p.runError && <div className="err">{p.runError}</div>}
      </section>

      {p.plan && (
        <section className="results">
          <h2>3. O que seu plano significa</h2>
          {p.plan.meta.algo.includes("local") && <p className="demo-notice">Resultado da demonstração no navegador — útil para explorar a interface, mas não é uma recomendação operacional do solucionador Rust.</p>}
          <div className="result-hero"><strong>{p.plan.recommended_p}</strong><span>{p.plan.recommendation_basis === "full_fleet_deployed" ? "unidades alocadas — toda a frota disponível" : p.plan.recommendation_basis === "coverage_saturated" ? "unidades alocadas — mais unidades não aumentariam a cobertura" : "unidades sugeridas para este turno"}</span></div>
          <p className="help">{p.plan.recommendation_basis === "full_fleet_deployed"
            ? `Todos os veículos disponíveis foram alocados, porque cada um ainda cobre demanda que ficaria descoberta. ${rec?.sla_met ? "Todas as metas de serviço são atendidas." : "Mesmo assim, nem todas as metas de serviço são atendidas."} Os ganhos começam a diminuir a partir de ${p.plan.elbow_p} unidades.`
            : p.plan.recommendation_basis === "coverage_saturated"
            ? "Alguns veículos não foram alocados: nenhum local restante aumentaria a cobertura, ou os limites por local e por setor e as regras de pareamento os impedem."
            : p.plan.recommendation_basis === "sla_target_met"
            ? "Esta é a menor frota entre os planos testados que atende às metas de cobertura, tempo de resposta e setor."
            : "O planejador sugere parar aqui porque adicionar unidades gera ganhos menores de cobertura. Este plano não atende a todas as metas de serviço; isso não comprova que a alocação seja ótima."}</p>
          <div className="metric-card"><b>{rec?.pct_risk_covered.toFixed(1)}% de cobertura de risco modelada</b><p>Parcela da demanda ponderada do conjunto de dados coberta pelo modelo de resposta. Não representa a área territorial coberta nem uma previsão de crimes evitados.</p></div>
          <div className="metric-card"><b>{rec?.mean_response_time_min.toFixed(1)} min de tempo médio de resposta modelado</b><p>Estimativa ponderada pela demanda, não uma garantia de chegada. Áreas não alcançadas recebem uma penalidade nessa média.</p></div>
          <div className="metric-card"><b>{cost?.toFixed(1)} pontos de custo relativo</b><p>Soma dos custos das unidades alocadas no conjunto de dados. São pontos de comparação, não reais nem um orçamento monetário.</p></div>
          <div className="metric-card"><b>{rec?.equity_floors_met ? "Todos os setores atingem o mínimo" : "Alguns setores precisam de mais cobertura"}</b><p>O setor com menor cobertura tem {rec?.worst_region_coverage_pct.toFixed(1)}%. Uma média alta na cidade ainda pode esconder lacunas locais.</p></div>
          <h3>Equipes alocadas no mapa</h3>
          {typeCounts.map(([t, n]) => <div className="kv" key={t}><span>{unitTypeLabel(t)}</span><b>{n}</b></div>)}
          <details><summary>Detalhamento por setor</summary><p className="help">Cobertura comparada com a meta mínima de cada setor.</p>
            {p.plan.recommended_allocation.per_region.map((r) => <div className="district-row" key={r.region_id}><b>{p.instance?.regions.find((x) => x.region_id === r.region_id)?.name ?? r.region_id}</b><span>{r.coverage_pct.toFixed(1)}% coberto · meta {r.floor_pct.toFixed(0)}%</span><span className={r.floor_met ? "positive" : "warn"}>{r.floor_met ? "Meta atingida" : "Abaixo da meta"}</span></div>)}
          </details>
          {typeof p.plan.meta.reach_scale === "number" && Math.abs(p.plan.meta.reach_scale - 1) > 0.01 && <p className="help">Alcance de cada veículo {p.plan.meta.reach_scale > 1 ? "ampliado" : "reduzido"} {p.plan.meta.reach_scale.toLocaleString("pt-BR", { maximumFractionDigits: 2 })}× porque a frota informada é {p.plan.meta.reach_scale > 1 ? "menor" : "maior"} que a frota de referência do conjunto de dados{typeof p.plan.meta.reference_fleet_size === "number" ? ` (${p.plan.meta.reference_fleet_size.toLocaleString("pt-BR")} veículos)` : ""}. Com menos veículos, cada um cobre uma área maior, com tempos de deslocamento mais longos.</p>}
          <details><summary>Detalhes técnicos do resultado</summary><p className="help">{planSummary(p.plan)}</p><div className="kv"><span>Método</span><b>{p.plan.meta.algo}</b></div><div className="kv"><span>Tempo de cálculo</span><b>{p.plan.meta.elapsed_ms} ms</b></div></details>
          <button className="export" onClick={p.onExport}>Exportar resultado (JSON)</button>
          <p className="help">Baixa um arquivo com o pedido enviado, a posição de cada veículo (com coordenadas), a cobertura por distrito e a curva de dimensionamento.</p>
        </section>
      )}
    </aside>
  );
}

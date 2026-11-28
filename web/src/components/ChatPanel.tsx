import { useEffect, useRef, useState } from "react";
import type { Instance, PlanResponse } from "../types";
import { checkInstance, CONVERSION_CHECKLIST } from "../schemaCheck";
import { totalCost } from "./LeftPanel";
import { planSummary, unitTypeLabel, zoneTierLabel } from "../displayLabels";

interface Msg { role: "user" | "bot"; text: string }

interface Props {
  instance: Instance | null;
  plan: PlanResponse | null;
}

const WELCOME: Msg = {
  role: "bot",
  text:
    "Olá — sou o assistente do Yama (em desenvolvimento: baseado em regras, ainda sem modelo de linguagem).\n\n" +
    "Posso:\n• explicar qualquer número da solução\n" +
    "• resumir a instância carregada\n" +
    "• ajudar a converter seus dados para o formato de instância — tente \"converter minha instância\" ou cole um arquivo JSON",
};

function answer(q: string, inst: Instance | null, plan: PlanResponse | null): string {
  const s = q.toLowerCase();

  if (/(coverage|cobertura)/.test(s) && !/(floor|piso|mínim)/.test(s)) return "Cobertura é a estimativa do modelo sobre quanto da demanda ponderada pode ser atendida pelas equipes alocadas. Quanto maior, melhor, mas 90% de cobertura não significa que 90% dos crimes serão evitados nem que 90% do território esteja protegido. Confira também o detalhamento por setor: uma média alta pode esconder áreas com pouca cobertura.";
  if (/(explain my result|explique (meu|o) resultado|explique meu plano|explicar resultado)/.test(s)) {
    if (!plan) return "Escolha uma amostra à esquerda e clique em Criar plano de patrulhamento. Depois posso explicar os resultados.";
    const point = plan.sizing_curve.find((x) => x.p === plan.recommended_p);
    return `${planSummary(plan)} ${point?.equity_floors_met ? "Todos os setores atingem sua meta mínima de cobertura." : "Alguns setores ainda estão abaixo de suas metas mínimas de cobertura, mesmo que o resultado da cidade pareça bom."} ${point?.sla_met ? "Esta frota testada atende a todas as metas de serviço." : "A recomendação usa o ponto em que unidades adicionais trazem ganhos menores; nem todas as metas de serviço foram atingidas."} São estimativas do modelo, não garantias. Resultados da demonstração no navegador não são recomendações operacionais do solucionador.`;
  }

  if (/(convert|converter|format|formato|schema|esquema|my instance|minha instância|checklist|required|obrigat)/.test(s)) {
    return CONVERSION_CHECKLIST + "\n\nEnvie seu JSON pelo painel à esquerda — vou apontar violações do contrato.";
  }
  if (/(coverage_floor|floor|piso|mínimo por setor)/.test(s))
    return "coverage_floor é a parcela mínima da demanda de cada setor que deve ser coberta (0–1). Se os pisos de equidade não forem atingidos, sla_met=false e o piso aparece em vermelho na tabela de setores.";
  if (/(zone_tier|higharmedrisk|restrictedroad|regularurban|classificação da zona|alto risco armado|via restrita|área urbana regular)/.test(s))
    return `A doutrina de ZoneTier: ${zoneTierLabel("RegularUrban")} (RegularUrban) permite todas as unidades; ${zoneTierLabel("RestrictedRoad")} (RestrictedRoad) permite motos; células de ${zoneTierLabel("HighArmedRisk")} (HighArmedRisk) só podem ser cobertas a partir de PBs com is_perimeter_access (com eficácia reduzida por perimeter_factor) ou por pares de equipes táticas (TacticalUnit).`;
  if (/(perimeter|perímetro)/.test(s))
    return "PBs com is_perimeter_access ficam nas entradas de áreas de risco. Podem cobrir microzonas na borda de áreas restritas com eficácia perimeter_factor (γ≈0,35) — contenção pelo perímetro, em vez de entrada no interior.";
  if (/(min_paired|pair|dupla|paread)/.test(s))
    return "min_paired_units=2 significa que o PB só aceita blocos atômicos de duas unidades (pareamento tático para atuação em áreas de HighArmedRisk). max_units limita o total de unidades no mesmo PB.";
  if (/(p_max|sizing curve|curva de dimensionamento|tamanho da frota)/.test(s))
    return "p_max limita a faixa de tamanhos da frota do turno. A curva de dimensionamento mostra a cobertura do risco ponderado para cada tamanho; o cotovelo ocorre quando o ganho marginal cai abaixo de ε% por unidade.";
  if (/(elbow|marginal|cotovelo|ganho marginal)/.test(s))
    return "O cotovelo é o menor tamanho de frota em que cada unidade adicional gera menos de ε% de cobertura (janela de 2 etapas). Se não for possível atingir o SLA, a recomendação usa esse ponto.";
  if (/(sla|meta de atendimento)/.test(s))
    return "sla_met exige os três critérios: cobertura ≥ min_coverage_pct, tempo médio de resposta ≤ max_mean_response_min e todos os pisos regionais atingidos. Os padrões vêm do perfil (equilibrado: 85% / 5,0 min / 0,8%).";
  if (/(cost|custo|unit_cost)/.test(s))
    return `unit_cost é o custo relativo por turno de cada tipo de unidade (Viatura padrão (StandardPatrol)=1, Moto (MotoPatrol)≈0,65, Equipe tática (TacticalUnit)≈2,2). O custo total = Σ unit_cost das unidades alocadas.${plan && inst ? ` Neste plano: ${totalCost(inst, plan).toFixed(1)}.` : ""}`;
  if (/(busy|ocupada|em atendimento)/.test(s))
    return "busy_units são unidades já comprometidas com ocorrências: contam para p_max e fleet_pool, mas não contribuem para a cobertura preventiva e não podem ser deslocadas.";
  if (/(preset|balanced|stable|max_response|perfil|equilibrado|estável|resposta mais rápida)/.test(s))
    return "Há três perfis operacionais: cobertura estável, com pouca movimentação (stable_low_move: 80% / 6,0 min / ε 1,0); equilibrado (balanced: 85% / 5,0 min / ε 0,8, padrão); resposta máxima (max_response: 90% / 4,2 min / ε 0,5). Os limites do SLA mudam conforme o perfil.";

  if (/(instance|instância|data|dados|cells|célula|microzonas|loaded|carregad)/.test(s)) {
    if (!inst) return "Nenhuma instância carregada — escolha um exemplo incluído ou envie um JSON à esquerda.";
    const tiers = [...new Set(inst.microzones.map((c) => c.zone_tier))];
    const crimes = inst.microzones.reduce((a, c) => a + c.weighted_crimes, 0);
    return `Instância "${inst.metadata.instance_id}": ${inst.microzones.length.toLocaleString("pt-BR")} microzonas, ${inst.base_points.length.toLocaleString("pt-BR")} pontos-base, ${inst.regions.length.toLocaleString("pt-BR")} setores, ${inst.travel_pb_to_cell.length.toLocaleString("pt-BR")} pares de deslocamento. Volume de ocorrências ponderadas: ${crimes.toFixed(0)}. Classificações de zona: ${tiers.map(zoneTierLabel).join(", ")}.`;
  }
  if (/(result|resultado|solution|solução|plan|plano|summary|resumo|recommend|recomend)/.test(s)) {
    if (!plan) return "Execute o planejador primeiro — depois explico o resultado.";
    const criterion = plan.recommendation_basis === "full_fleet_deployed"
      ? "toda a frota disponível foi alocada"
      : plan.recommendation_basis === "coverage_saturated"
      ? "a cobertura foi saturada"
      : plan.recommendation_basis === "sla_target_met"
      ? "metas de serviço atingidas"
      : "ganhos marginais decrescentes";
    return `${planSummary(plan)} Critério: ${criterion}. Cotovelo em p=${plan.elbow_p}.`;
  }
  if (/(worst|floor|region|equity|pior|piso|setor|equidade)/.test(s)) {
    if (!plan) return "Execute o planejador primeiro.";
    const worst = [...plan.recommended_allocation.per_region].sort((a, b) => a.coverage_pct - b.coverage_pct).slice(0, 3);
    return "Setores com menor cobertura:\n" + worst.map((r) => `• ${r.region_id}: ${r.coverage_pct.toFixed(1)}% (mínimo ${r.floor_pct.toFixed(0)}%${r.floor_met ? " ✓" : " ✗"})`).join("\n");
  }
  if (/(unit|assign|where|base point|unidade|aloc|onde|ponto-base|pb)/.test(s)) {
    if (!plan) return "Execute o planejador primeiro.";
    const m = new Map<string, number>();
    plan.recommended_allocation.assignments.forEach((a) => m.set(a.unit_type, (m.get(a.unit_type) ?? 0) + 1));
    return `${plan.recommended_allocation.assignments.length} unidades alocadas: ` +
      [...m.entries()].map(([t, n]) => `${n}× ${unitTypeLabel(t)}`).join(", ") +
      `. Os PBs alocados estão destacados no mapa (verde = viatura padrão, ciano = moto, roxo = equipe tática; contorno amarelo = acesso pelo perímetro).`;
  }
  if (/(hello|hi|hey|olá|oi|bom dia|boa tarde|boa noite)/.test(s)) return "Olá! Pergunte sobre a instância ou a solução, ou digite \"converter minha instância\" para ver a lista de requisitos do contrato.";
  if (/(who|what are you|wip|quem é|o que você é|em desenvolvimento)/.test(s))
    return "Sou um assistente baseado em regras e ainda estou em desenvolvimento. Respondo com base na instância, na solução carregada e no glossário da especificação — ainda não uso um modelo de linguagem.";
  return "Não entendi — por enquanto funciono com regras. Tente: \"explique a solução\", \"piores setores\", \"o que é coverage_floor\", \"resumo da instância\" ou \"converter minha instância\".";
}

export function ChatPanel({ instance, plan }: Props) {
  const [msgs, setMsgs] = useState<Msg[]>([WELCOME]);
  const [input, setInput] = useState("");
  const endRef = useRef<HTMLDivElement>(null);

  useEffect(() => { endRef.current?.scrollIntoView({ behavior: "smooth" }); }, [msgs]);
  useEffect(() => {
    if (plan) setMsgs((m) => [...m, { role: "bot", text: "Novo resultado disponível — " + planSummary(plan) }]);
  }, [plan]);

  const send = (text: string) => {
    const t = text.trim();
    if (!t) return;
    setMsgs((m) => [...m, { role: "user", text: t }]);
    setInput("");
    // JSON paste → run the contract check instead of the glossary
    if (t.startsWith("{")) {
      try {
        const r = checkInstance(JSON.parse(t));
        const out = r.ok
          ? "Este JSON é válido conforme o contrato de instância ✓" + (r.warnings.length ? "\nAvisos:\n" + r.warnings.map((w) => "• " + w).join("\n") : "")
          : "Problemas no contrato:\n" + r.errors.map((e) => "✗ " + e).join("\n") +
            (r.fixes.length ? "\n\nCorreções sugeridas:\n" + r.fixes.map((f) => "• " + f).join("\n") : "");
        setMsgs((m) => [...m, { role: "bot", text: out }]);
      } catch (e) {
        setMsgs((m) => [...m, { role: "bot", text: `JSON inválido: ${(e as Error).message}` }]);
      }
      return;
    }
    setTimeout(() => setMsgs((m) => [...m, { role: "bot", text: answer(t, instance, plan) }]), 150);
  };

  return (
    <aside className="panel right">
      <h2 className="chat-title">Assistente <span className="wip">Em desenvolvimento</span></h2>
      <div className="chat-log">
        {msgs.map((m, i) => (
          <div key={i} className={`msg ${m.role}`}>{m.text.split("\n").map((l, j) => <p key={j}>{l || " "}</p>)}</div>
        ))}
        <div ref={endRef} />
      </div>
      <div className="quick-questions">{["Explique meu resultado", "O que significa cobertura?", "O que significa custo?", "Piores setores", "Converter minha instância"].map((q) => <button key={q} onClick={() => send(q)}>{q}</button>)}</div>
      <div className="chat-input">
        <textarea
          value={input}
          placeholder='Pergunte sobre o plano… ou "converter minha instância"'
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(input); } }}
        />
        <button onClick={() => send(input)}>Enviar</button>
      </div>
    </aside>
  );
}

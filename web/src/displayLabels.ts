import type { PlanResponse } from "./types";

const UNIT_TYPE_LABELS: Record<string, string> = {
  StandardPatrol: "Viatura padrão",
  MotoPatrol: "Moto",
  TacticalUnit: "Equipe tática",
};

const ZONE_TIER_LABELS: Record<string, string> = {
  RegularUrban: "Área urbana regular",
  RestrictedRoad: "Via restrita",
  HighArmedRisk: "Alto risco armado",
};

export function unitTypeLabel(unitType: string): string {
  return UNIT_TYPE_LABELS[unitType] ?? unitType;
}

export function zoneTierLabel(zoneTier: string): string {
  return ZONE_TIER_LABELS[zoneTier] ?? zoneTier;
}

export function planSummary(plan: PlanResponse): string {
  const point = plan.sizing_curve.find((entry) => entry.p === plan.recommended_p);
  const counts = new Map<string, number>();
  for (const assignment of plan.recommended_allocation.assignments) {
    counts.set(assignment.unit_type, (counts.get(assignment.unit_type) ?? 0) + 1);
  }
  const composition = [...counts.entries()]
    .map(([type, count]) => `${count} ${unitTypeLabel(type)}`)
    .join(", ");
  const recommendation = plan.recommendation_basis === "full_fleet_deployed"
    ? "Frota completa alocada"
    : plan.recommendation_basis === "coverage_saturated"
    ? "Frota alocada até saturar a cobertura"
    : plan.recommendation_basis === "sla_target_met"
    ? "Frota recomendada"
    : "Melhor frota encontrada";

  return `${recommendation} para este turno: ${plan.recommended_p} unidades. ` +
    `Cobertura de risco modelada: ${point?.pct_risk_covered.toFixed(1) ?? "—"}%; ` +
    `tempo médio de resposta: ${point?.mean_response_time_min.toFixed(1) ?? "—"} min. ` +
    `Composição: ${composition || "nenhuma unidade alocada"}.`;
}

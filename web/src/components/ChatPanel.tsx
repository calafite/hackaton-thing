import { useEffect, useRef, useState } from "react";
import type { Instance, PlanResponse } from "../types";
import { checkInstance, CONVERSION_CHECKLIST } from "../schemaCheck";
import { totalCost } from "./LeftPanel";

interface Msg { role: "user" | "bot"; text: string }

interface Props {
  instance: Instance | null;
  plan: PlanResponse | null;
}

const WELCOME: Msg = {
  role: "bot",
  text:
    "Hi — I'm the PatrolOpt assistant (work in progress: rule-based, no LLM yet).\n\n" +
    "I can:\n• explain any number in the solution\n" +
    "• summarise the loaded instance\n" +
    "• help convert your data to the instance contract — try \"convert my instance\" or paste a JSON file",
};

function answer(q: string, inst: Instance | null, plan: PlanResponse | null): string {
  const s = q.toLowerCase();

  if (/coverage/.test(s) && !/floor/.test(s)) return "Coverage is the model’s estimate of how much weighted demand the assigned teams can serve. Higher is better, but 90% coverage does not mean 90% of crimes will be prevented, or 90% of land is protected. Look at the district breakdown too: a high average can hide areas with little coverage.";
  if (/explain my result/.test(s)) {
    if (!plan) return "Choose a sample on the left and click Create patrol plan. Then I can explain your numbers.";
    const point = plan.sizing_curve.find((x) => x.p === plan.recommended_p);
    return `The plan suggests ${plan.recommended_p} units. It estimates ${point?.pct_risk_covered.toFixed(1)}% modeled risk coverage and ${point?.mean_response_time_min.toFixed(1)} minutes average response. ${point?.equity_floors_met ? "Every district meets its minimum coverage target." : "Some districts remain below their minimum coverage targets, even if the citywide number looks good."} ${plan.recommendation_basis === "sla_target_met" ? "This tested fleet meets all service targets." : "The recommendation uses the point where extra units bring smaller gains; not all service targets were met."} These are model estimates, not guarantees. Browser-demo results are not production solver recommendations.`;
  }

  if (/convert|format|schema|schema v1|my instance|checklist|required/.test(s)) {
    return CONVERSION_CHECKLIST + "\n\nUpload your JSON via the left panel — I'll flag contract violations.";
  }
  if (/coverage_floor|floor/.test(s))
    return "coverage_floor is the per-region minimum demand share that must be covered (0–1). Equity floors unmet → sla_met=false and the floor appears in red in the region table.";
  if (/zone_tier|higharmedrisk|restrictedroad|regularurban/.test(s))
    return "ZoneTier doctrine: RegularUrban is open to all units; RestrictedRoad allows moto; HighArmedRisk cells can only be covered from is_perimeter_access PBs (attenuated by perimeter_factor) or by TacticalUnit pairs.";
  if (/perimeter/.test(s))
    return "is_perimeter_access PBs sit on enclave throats. They can cover border microzones of restricted zones at perimeter_factor (γ≈0.35) effectiveness — perimeter containment rather than interior entry.";
  if (/min_paired|pair/.test(s))
    return "min_paired_units=2 means the PB only accepts atomic two-unit blocks (tactical pairing for HighArmedRisk staging). max_units caps total stacking per PB.";
  if (/p_max|sizing curve|fleet size/.test(s))
    return "p_max caps the shift fleet sweep. The sizing curve shows weighted-risk coverage at each fleet size; the elbow is where marginal gain drops below ε%/unit.";
  if (/elbow|marginal/.test(s))
    return "The elbow is the smallest fleet size where adding units yields < ε% coverage each (2-step window). If the SLA is unreachable, the recommendation falls back to it.";
  if (/sla/.test(s))
    return "sla_met needs all three: coverage ≥ min_coverage_pct, mean response ≤ max_mean_response_min, and every regional floor met. Defaults come from the preset (balanced: 85% / 5.0 min / 0.8%).";
  if (/cost|unit_cost/.test(s))
    return `unit_cost is the relative shift cost per unit type (StandardPatrol=1, MotoPatrol≈0.65, TacticalUnit≈2.2). Overall cost = Σ unit_cost over assigned units.${plan && inst ? ` This plan: ${totalCost(inst, plan).toFixed(1)}.` : ""}`;
  if (/busy/.test(s))
    return "busy_units are pre-committed on incidents: they count toward p_max and fleet_pool but contribute no preventive coverage and are immovable.";
  if (/preset|balanced|stable|max_response/.test(s))
    return "Three operational profiles: stable_low_move (80% cov / 6.0min / ε1.0, conservative), balanced (85/5.0/0.8, default), max_response (90/4.2/0.5, surge). SLA thresholds change per preset.";

  if (/instance|data|cells|loaded/.test(s)) {
    if (!inst) return "No instance loaded yet — pick a bundled example or upload a JSON on the left.";
    const tiers = [...new Set(inst.microzones.map((c) => c.zone_tier))];
    const crimes = inst.microzones.reduce((a, c) => a + c.weighted_crimes, 0);
    return `Instance "${inst.metadata.instance_id}": ${inst.microzones.length.toLocaleString()} microzones, ${inst.base_points.length} base points, ${inst.regions.length} regions, ${inst.travel_pb_to_cell.length.toLocaleString()} travel pairs. Weighted-crime mass ${crimes.toFixed(0)}. Zone tiers: ${tiers.join(", ")}.`;
  }
  if (/result|solution|plan|summary|recommend/.test(s)) {
    if (!plan) return "Run the solver first — I'll explain whatever comes back.";
    return plan.summary_banner + ` Basis: ${plan.recommendation_basis}. Elbow at p=${plan.elbow_p}.`;
  }
  if (/worst|floor|region|equity/.test(s)) {
    if (!plan) return "Run the solver first.";
    const worst = [...plan.recommended_allocation.per_region].sort((a, b) => a.coverage_pct - b.coverage_pct).slice(0, 3);
    return "Lowest-covered regions:\n" + worst.map((r) => `• ${r.region_id}: ${r.coverage_pct.toFixed(1)}% (floor ${r.floor_pct.toFixed(0)}%${r.floor_met ? " ✓" : " ✗"})`).join("\n");
  }
  if (/unit|assign|where|base point/.test(s)) {
    if (!plan) return "Run the solver first.";
    const m = new Map<string, number>();
    plan.recommended_allocation.assignments.forEach((a) => m.set(a.unit_type, (m.get(a.unit_type) ?? 0) + 1));
    return `Assigned ${plan.recommended_allocation.assignments.length} placement units: ` +
      [...m.entries()].map(([t, n]) => `${n}×${t}`).join(", ") +
      `. Assigned PBs are highlighted on the map (green patrol, cyan moto, purple tactical; yellow ring = perimeter access).`;
  }
  if (/hello|hi|hey/.test(s)) return "Hello! Ask me about the instance, the solution, or type \"convert my instance\" for the contract checklist.";
  if (/who|what are you|wip/.test(s))
    return "A rule-based helper (work in progress). I answer from the loaded instance/solution and the spec glossary — no LLM behind me yet.";
  return "I didn't get that — I'm rule-based for now. Try: \"explain the solution\", \"worst regions\", \"what is coverage_floor\", \"instance summary\", or \"convert my instance\".";
}

export function ChatPanel({ instance, plan }: Props) {
  const [msgs, setMsgs] = useState<Msg[]>([WELCOME]);
  const [input, setInput] = useState("");
  const endRef = useRef<HTMLDivElement>(null);

  useEffect(() => { endRef.current?.scrollIntoView({ behavior: "smooth" }); }, [msgs]);
  useEffect(() => {
    if (plan) setMsgs((m) => [...m, { role: "bot", text: "New solution arrived — " + plan.summary_banner }]);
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
          ? "That JSON is a valid instance contract ✓" + (r.warnings.length ? "\nWarnings:\n" + r.warnings.map((w) => "• " + w).join("\n") : "")
          : "Contract problems:\n" + r.errors.map((e) => "✗ " + e).join("\n") +
            (r.fixes.length ? "\n\nSuggested fixes:\n" + r.fixes.map((f) => "• " + f).join("\n") : "");
        setMsgs((m) => [...m, { role: "bot", text: out }]);
      } catch (e) {
        setMsgs((m) => [...m, { role: "bot", text: `Not valid JSON: ${(e as Error).message}` }]);
      }
      return;
    }
    setTimeout(() => setMsgs((m) => [...m, { role: "bot", text: answer(t, instance, plan) }]), 150);
  };

  return (
    <aside className="panel right">
      <h2 className="chat-title">Assistant <span className="wip">WIP</span></h2>
      <div className="chat-log">
        {msgs.map((m, i) => (
          <div key={i} className={`msg ${m.role}`}>{m.text.split("\n").map((l, j) => <p key={j}>{l || " "}</p>)}</div>
        ))}
        <div ref={endRef} />
      </div>
      <div className="quick-questions">{["Explain my result", "What does coverage mean?", "What does cost mean?", "Worst regions", "Convert my instance"].map((q) => <button key={q} onClick={() => send(q)}>{q}</button>)}</div>
      <div className="chat-input">
        <textarea
          value={input}
          placeholder='Ask about the plan… or "convert my instance"'
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(input); } }}
        />
        <button onClick={() => send(input)}>send</button>
      </div>
    </aside>
  );
}

import type { SizingPoint } from "../types";

interface Props {
  curve: SizingPoint[];
  recommended: number;
  elbow: number;
}

// Small inline SVG: coverage% vs fleet size, with elbow + recommendation marks.
export function CurveChart({ curve, recommended, elbow }: Props) {
  const W = 300, H = 120, PL = 34, PB = 20, PT = 8, PR = 6;
  if (!curve.length) return null;
  const xs = curve.map((c) => c.p);
  const ys = curve.map((c) => c.pct_risk_covered);
  const x0 = Math.min(...xs), x1 = Math.max(...xs);
  const y1 = Math.max(100, Math.max(...ys) * 1.05);
  const X = (p: number) => PL + ((p - x0) / Math.max(1, x1 - x0)) * (W - PL - PR);
  const Y = (v: number) => PT + (1 - v / y1) * (H - PT - PB);
  const path = curve.map((c, i) => `${i ? "L" : "M"}${X(c.p).toFixed(1)},${Y(c.pct_risk_covered).toFixed(1)}`).join(" ");
  return (
    <svg viewBox={`0 0 ${W} ${H}`} className="curve">
      <text x={2} y={PT + 6} className="ax">% cob.</text>
      <text x={W - 42} y={H - 6} className="ax">frota (p)</text>
      {[0, 50, 100].map((v) => (
        <g key={v}>
          <line x1={PL} y1={Y(v)} x2={W - PR} y2={Y(v)} className="grid" />
          <text x={4} y={Y(v) + 4} className="ax">{v}</text>
        </g>
      ))}
      <path d={path} className="curve-line" fill="none" />
      <line x1={X(elbow)} y1={PT} x2={X(elbow)} y2={H - PB} className="mark elbow" />
      <line x1={X(recommended)} y1={PT} x2={X(recommended)} y2={H - PB} className="mark rec" />
      <text x={X(recommended)} y={PT + 8} className="marklabel">p*={recommended}</text>
      {curve.map((c) => (
        <circle key={c.p} cx={X(c.p)} cy={Y(c.pct_risk_covered)} r={c.sla_met ? 2.6 : 1.6}
          className={c.sla_met ? "pt sla" : c.equity_floors_met ? "pt floor" : "pt"}>
          <title>{`p=${c.p}: ${c.pct_risk_covered.toFixed(1)}% de cobertura, ${c.mean_response_time_min.toFixed(1)} min, pior região: ${c.worst_region_coverage_pct.toFixed(0)}%`}</title>
        </circle>
      ))}
    </svg>
  );
}

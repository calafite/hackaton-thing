import type { Instance, PlanRequest, PlanResponse } from "./types";

export const API_BASE: string =
  (import.meta.env.VITE_API_BASE as string | undefined) ?? "/api";

async function parseErr(res: Response): Promise<string> {
  try {
    const body = await res.json();
    if (body?.error?.message) return `Erro HTTP ${res.status}: ${body.error.message}`;
    return `Erro HTTP ${res.status}: ${JSON.stringify(body).slice(0, 300)}`;
  } catch {
    return `Erro HTTP ${res.status}`;
  }
}

export async function postPlan(req: PlanRequest, base = API_BASE): Promise<PlanResponse> {
  const res = await fetch(`${base}/plan`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(req),
  });
  if (!res.ok) throw new Error(await parseErr(res));
  return (await res.json()) as PlanResponse;
}

export async function listInstances(base = API_BASE): Promise<string[]> {
  const res = await fetch(`${base}/instances`);
  if (!res.ok) throw new Error(await parseErr(res));
  const body = await res.json();
  return Array.isArray(body) ? body : (body.instances ?? []);
}

export async function fetchInstance(ref: string, base = API_BASE): Promise<Instance> {
  const res = await fetch(`${base}/instances/${encodeURIComponent(ref)}`);
  if (!res.ok) throw new Error(await parseErr(res));
  return (await res.json()) as Instance;
}

export async function healthCheck(base = API_BASE): Promise<boolean> {
  try {
    const res = await fetch(`${base}/healthz`, { signal: AbortSignal.timeout(3000) });
    return res.ok;
  } catch {
    return false;
  }
}

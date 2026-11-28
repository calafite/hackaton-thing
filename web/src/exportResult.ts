import type { Instance, PlanRequest, PlanResponse } from "./types";

// The request as sent, minus the inline dataset (which can be tens of MB).
export type ExportedRequest = Omit<PlanRequest, "instance">;

// Self-contained record of one planning run: what was asked, on which dataset,
// what came back, and where each assigned vehicle goes on the ground.
export function buildResultExport(
  instance: Instance,
  instanceName: string,
  request: ExportedRequest,
  plan: PlanResponse,
) {
  const pbOf = new Map(instance.base_points.map((pb) => [pb.pb_id, pb]));
  return {
    exported_at: new Date().toISOString(),
    application: "Yama",
    dataset: {
      name: instanceName,
      instance_id: instance.metadata.instance_id,
      region_name: instance.metadata.region_name,
      microzones: instance.microzones.length,
      base_points: instance.base_points.length,
    },
    request,
    assignments: plan.recommended_allocation.assignments.map((a) => {
      const pb = pbOf.get(a.pb_id);
      return {
        ...a,
        pb_name: pb?.name ?? null,
        lat: pb?.lat ?? null,
        lon: pb?.lon ?? null,
        region_id: pb?.region_id ?? null,
      };
    }),
    plan,
  };
}

export function downloadJson(data: unknown, filename: string): void {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  link.remove();
  URL.revokeObjectURL(url);
}

export function resultFilename(instance: Instance, when = new Date()): string {
  const stamp = when.toISOString().slice(0, 19).replace(/[:T]/g, "-");
  const id = instance.metadata.instance_id.replace(/[^A-Za-z0-9._-]+/g, "-");
  return `yama-plano-${id}-${stamp}.json`;
}

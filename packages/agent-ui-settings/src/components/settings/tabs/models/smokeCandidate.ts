import type { LocalModelCatalog, LocalModelChatSmokeResult, LocalModelProbeResult } from "@rightkit/agent-ui-core/lib/types";

export function localModelSmokeCandidate(
  probe: LocalModelProbeResult | null,
  catalog: LocalModelCatalog | null,
) {
  return (
    probe?.models.find((model) => model.trim()) ??
    catalog?.recommendations.find((model) => model.modelSlug.trim())?.modelSlug
  );
}

/** A probe needs an idle panel and a URL; a chat smoke test also needs a model to call. */
export function localModelProbeActions(pending: string | null, baseUrl: string, candidate: string | undefined) {
  const canProbe = pending === null && Boolean(baseUrl.trim());
  return { canProbe, canSmoke: canProbe && Boolean(candidate) };
}

const PROBED_MODELS_SHOWN = 4;
const GPU_NOTES_SHOWN = 2;

export function probedModelPreview(models: readonly string[]): string {
  return models.slice(0, PROBED_MODELS_SHOWN).join(", ");
}

/** What a probe found, or why it failed. */
export function probeResultMessage(
  result: Pick<LocalModelProbeResult, "ok" | "modelCount" | "models" | "error">,
  labels: { passed: (modelCount: number, models: string) => string; noModels: string; failed: string },
): string {
  if (!result.ok) return result.error || labels.failed;
  return labels.passed(result.modelCount, probedModelPreview(result.models) || labels.noModels);
}

/** What the model answered in a chat smoke test, or why it failed. */
export function chatSmokeResultMessage(
  result: Pick<LocalModelChatSmokeResult, "ok" | "model" | "responsePreview" | "error">,
  labels: { passed: (model: string, reply: string) => string; emptyReply: string; failed: string },
): string {
  if (!result.ok) return result.error || labels.failed;
  return labels.passed(result.model, result.responsePreview || labels.emptyReply);
}

export function detectedRuntimeCount(runtimes: readonly { detected: boolean }[]): number {
  return runtimes.filter((runtime) => runtime.detected).length;
}

/** GPU notes explain a missing device, so they show only when none was found. */
export function visibleGpuNotes(hardware: { gpuDevices: readonly unknown[]; gpuNotes: readonly string[] }): string[] {
  return hardware.gpuDevices.length === 0 ? hardware.gpuNotes.slice(0, GPU_NOTES_SHOWN) : [];
}

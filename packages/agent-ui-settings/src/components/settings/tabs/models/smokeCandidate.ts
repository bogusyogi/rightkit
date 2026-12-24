import type { LocalModelCatalog, LocalModelProbeResult } from "@rightkit/agent-ui-core/lib/types";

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

export function detectedRuntimeCount(runtimes: readonly { detected: boolean }[]): number {
  return runtimes.filter((runtime) => runtime.detected).length;
}

/** GPU notes explain a missing device, so they show only when none was found. */
export function visibleGpuNotes(hardware: { gpuDevices: readonly unknown[]; gpuNotes: readonly string[] }): string[] {
  return hardware.gpuDevices.length === 0 ? hardware.gpuNotes.slice(0, GPU_NOTES_SHOWN) : [];
}

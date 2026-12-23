import type { LocalModelCatalog } from "@rightkit/agent-ui-core/lib/types";

type Gpu = LocalModelCatalog["hardware"]["gpuDevices"][number];
type Recommendation = LocalModelCatalog["recommendations"][number];

/** The largest memory of any GPU, in MB; null when none reports its memory. */
export function largestGpuMemoryMb(gpus: readonly Gpu[]): number | null {
  const largest = Math.max(0, ...gpus.map((gpu) => gpu.memoryMb ?? 0));
  return largest > 0 ? largest : null;
}

/** The VRAM a model wants (recommended, else minimum) and the VRAM found, in MB; null when unknown or zero. */
export function localModelVram(
  model: Pick<Recommendation, "recommendedVramMb" | "minVramMb" | "detectedVramMb">,
): { targetMb: number | null; detectedMb: number | null } {
  return {
    targetMb: (model.recommendedVramMb ?? model.minVramMb) || null,
    detectedMb: model.detectedVramMb || null,
  };
}

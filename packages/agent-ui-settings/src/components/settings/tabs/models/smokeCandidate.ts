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

/** The current model first, then the rest, one entry per provider and model. */
export function orderModels<M extends { provider: string; modelSlug: string }>(
  models: readonly M[],
  isCurrent: (model: M) => boolean,
): M[] {
  const seen = new Set<string>();
  return [...models]
    .sort((a, b) => Number(isCurrent(b)) - Number(isCurrent(a)))
    .filter((model) => {
      const key = `${model.provider}/${model.modelSlug}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
}

export function modelEntryBadge(current: boolean, supportsTools: boolean): "current" | "tools" | "text" {
  if (current) return "current";
  return supportsTools ? "tools" : "text";
}

import { inferenceSelectionKey, type InferenceSelection } from "@rightkit/agent-ui-core/lib/types/inference";
import { selectionForEntry } from "@rightkit/agent-ui-core/lib/settingsModelSelection";

export function plainRoleName(id: string): string {
  const words = id.replace(/[-_]/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export function roleModelChoices(
  entries: readonly Parameters<typeof selectionForEntry>[0][],
  messages: { unavailable: (modelId: string) => string; notChosen: string },
) {
  const models = new Map(
    entries.map((entry) => {
      const selection = selectionForEntry(entry);
      return [
        inferenceSelectionKey(selection),
        { selection, label: `${entry.displayName || entry.modelSlug} · ${entry.provider}` },
      ] as const;
    }),
  );
  const options = [...models].map(([value, model]) => ({ value, label: model.label }));
  const withCurrent = (selection: InferenceSelection | null | undefined) => {
    const key = inferenceSelectionKey(selection);
    if (models.has(key)) return options;
    return [
      { value: key, label: selection ? messages.unavailable(selection.modelId) : messages.notChosen },
      ...options,
    ];
  };
  return { models, options, withCurrent };
}

export function splitRoleAgents<A extends { id: string }>(
  agents: readonly A[],
  mainOrder: readonly string[],
  leadId: string,
) {
  return {
    main: mainOrder.flatMap((id) => agents.filter((agent) => agent.id === id)),
    others: agents.filter((agent) => !mainOrder.includes(agent.id) && agent.id !== leadId),
  };
}

export function withRoleSelection<D extends { roleSelections?: Record<string, InferenceSelection | null> | null }>(
  draft: D,
  id: string,
  selection: InferenceSelection | null,
) {
  return { ...draft, roleSelections: { ...(draft.roleSelections ?? {}), [id]: selection } };
}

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

/**
 * The role change a picker key stands for: a blank key clears the role's own model (it follows the
 * conductor again); an unknown key yields no change.
 */
export function roleSelectionForKey(
  models: ReadonlyMap<string, { selection: InferenceSelection }>,
  key: string,
): { selection: InferenceSelection | null } | undefined {
  if (!key) return { selection: null };
  const model = models.get(key);
  return model ? { selection: model.selection } : undefined;
}

export function withRoleSelection<D extends { roleSelections?: Record<string, InferenceSelection | null> | null }>(
  draft: D,
  id: string,
  selection: InferenceSelection | null,
) {
  return { ...draft, roleSelections: { ...(draft.roleSelections ?? {}), [id]: selection } };
}

/** Each role has its own model only when the split is both available and chosen. */
export function rolesArePerRole(draft: { roleModelSplitAvailable?: boolean; roleModelMode?: string }): boolean {
  return Boolean(draft.roleModelSplitAvailable) && draft.roleModelMode === "split";
}

/** A role whose selection has the primary's key follows the primary. */
export function followsPrimary(selection: InferenceSelection, primaryKey: string): boolean {
  return inferenceSelectionKey(selection) === primaryKey;
}

/** The roles a roles pane lists first, in the order a run uses them. */
export const MAIN_ROLE_ORDER = ["planner", "coder", "signoff", "challenger", "auditor", "architect"] as const;

/** The role that is the primary model itself, so it has no row of its own. */
export const PRIMARY_ROLE_ID = "conductor";

/** A role with no selection of its own uses the primary. */
export function roleSelectionFor(
  draft: { roleSelections?: Record<string, InferenceSelection | null> | null; primarySelection: InferenceSelection },
  id: string,
): InferenceSelection {
  return draft.roleSelections?.[id] ?? draft.primarySelection;
}

type RoleDraft = {
  roleSelections?: Record<string, InferenceSelection | null> | null;
  primarySelection: InferenceSelection;
};

/** The role tab's changes to a draft; a picker key that matches no model changes nothing. */
export function roleDraftEdits<Draft extends RoleDraft & { roleModelMode?: unknown }>(
  draft: Draft,
  models: ReadonlyMap<string, { selection: InferenceSelection }>,
  onDraft: (draft: Draft) => void,
) {
  return {
    setPrimary: (key: string) => {
      const model = models.get(key);
      if (model) onDraft({ ...draft, primarySelection: model.selection });
    },
    setRoleModel: (id: string, key: string) => {
      const change = roleSelectionForKey(models, key);
      if (change) onDraft(withRoleSelection(draft, id, change.selection));
    },
    setMode: (roleModelMode: Draft["roleModelMode"]) => onDraft({ ...draft, roleModelMode }),
  };
}

/** A role's picker: a role that follows the primary has the blank value and no extra option for it. */
export function rolePickerState<Option>(
  draft: RoleDraft,
  id: string,
  primaryKey: string,
  options: Option[],
  withCurrent: (selection: InferenceSelection) => Option[],
) {
  const selection = roleSelectionFor(draft, id);
  const follows = followsPrimary(selection, primaryKey);
  return { value: follows ? "" : inferenceSelectionKey(selection), options: follows ? options : withCurrent(selection) };
}

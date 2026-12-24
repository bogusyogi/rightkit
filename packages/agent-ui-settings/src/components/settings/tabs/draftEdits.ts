/** A draft with some of its own fields changed. */
export function patchDraft<Draft extends object>(draft: Draft, patch: Partial<Draft>): Draft {
  return { ...draft, ...patch };
}

/** A draft with some fields of one of its sections changed. */
export function patchDraftSection<Draft extends object, Section extends keyof Draft>(
  draft: Draft,
  section: Section,
  patch: Partial<Draft[Section]>,
): Draft {
  return { ...draft, [section]: { ...(draft[section] as object), ...patch } };
}

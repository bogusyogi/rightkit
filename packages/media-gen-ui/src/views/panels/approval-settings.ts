// Approval freshness for the quality gates. An approved draft covers exactly the settings it was
// previewed with: once any of them changes, the approval no longer covers what Generate would send.
// Kept free of React so node tests load it directly.

export const STALE_SETTINGS_MESSAGE = 'The settings changed after the preflight. Run the preflight again.';

/** True when the settings the draft was previewed with are the settings in view now. */
export function isSettingsCurrent(draftSettings: string | null, settings: string): boolean {
  return draftSettings !== null && draftSettings === settings;
}

/** The operator's own prompt, and the rendered prompt a panel wrote over it on approval. */
export interface PromptMemory {
  typed: string;
  rendered: string | null;
}

/**
 * The memory once the composer shows `prompt`. The rendered prompt is the panel's own text and leaves
 * the typed prompt as it was, also after the approval is dropped for a new preflight; any other text
 * is the operator's.
 */
export function trackPrompt(memory: PromptMemory, prompt: string): PromptMemory {
  if (prompt === memory.typed || prompt === memory.rendered) return memory;
  return { typed: prompt, rendered: null };
}

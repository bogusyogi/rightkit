// Approval freshness for the quality gates. An approved draft covers exactly the settings it was
// previewed with: once any of them changes, the approval no longer covers what Generate would send.
// Kept free of React so node tests load it directly.

export const STALE_SETTINGS_MESSAGE = 'The settings changed after the preflight. Run the preflight again.';

/** True when the settings the draft was previewed with are the settings in view now. */
export function isSettingsCurrent(draftSettings: string | null, settings: string): boolean {
  return draftSettings !== null && draftSettings === settings;
}

/** Settings can't load: a workspace is open, but no draft, status or pending load exists. */
export function isSettingsConfigUnavailable({
  workspaceRoot,
  settingsDraft,
  settingsConfigStatus,
  settingsConfigPending,
}: {
  workspaceRoot: string;
  settingsDraft: unknown;
  settingsConfigStatus: unknown;
  settingsConfigPending: unknown;
}): boolean {
  return Boolean(workspaceRoot.trim() && !settingsDraft && !settingsConfigStatus && !settingsConfigPending);
}

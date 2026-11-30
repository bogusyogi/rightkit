export function requiresDesktopAgentSurface(app, profile, data) {
  return profile === "desktop" && (data?.defaultApps ?? []).includes(app);
}

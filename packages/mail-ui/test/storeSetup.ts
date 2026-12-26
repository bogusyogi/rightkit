// The mail store needs the appearance and the preferences set up before its first read. Call once per test file, after the
// test has put its `window` and `localStorage` in place.
export async function setUpStore(): Promise<void> {
  const { configureMailAppearance } = await import("../src/lib/theme");
  configureMailAppearance({
    presets: [
      { id: "night", mode: "dark", label: "Night", tokens: {} },
      { id: "day", mode: "light", label: "Day", tokens: {} },
    ],
    fonts: [{ id: "plain", label: "Plain", family: "sans-serif" }],
    defaults: { dark: "night", light: "day", font: "plain" },
    storageKeys: { mode: "mode", preset: "preset", font: "font" },
  } as never);
  const { initPreferences } = await import("../src/lib/preferences");
  await initPreferences({ load: async () => ({ values: {}, revision: 0 }), patch: async () => ({ values: {}, revision: 1 }) });
}

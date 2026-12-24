// A link from a workspace view when no message is open.
import test from "node:test";
import assert from "node:assert/strict";

test("a Drive link opens a new message that holds a link, not its source", async () => {
  const stored = new Map<string, string>();
  const scope = globalThis as unknown as { window?: unknown; localStorage?: unknown };
  const before = { window: scope.window, localStorage: scope.localStorage };
  scope.localStorage = {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => void stored.set(key, value),
    removeItem: (key: string) => void stored.delete(key),
  };
  scope.window = { localStorage: scope.localStorage, addEventListener: () => {}, matchMedia: () => ({ matches: false, addEventListener: () => {} }) };
  try {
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
    const { useAppStore } = await import("../src/store/index");
    const { mailWorkspaceHost } = await import("../src/workspaceHost");
    const opened: { bodyHtml?: string; body: string }[] = [];
    useAppStore.setState({
      compose: null,
      activeAccount: "me@example.com",
      aliasSigs: { "me@example.com": "" },
      openDraft: (draft) => void opened.push(draft),
    });
    mailWorkspaceHost.linkIntoCompose('<a href="https://example.com/f">file</a>');
    assert.equal(opened[0].bodyHtml, '<a href="https://example.com/f">file</a><br><br>');
    assert.ok(!opened[0].body.includes("<a"));
    // The workspace views colour people from the mail host's palette, the shared one when it gave none.
    const { AVATAR_COLORS } = await import("@rightkit/workspace-ui/lib/avatar");
    assert.deepEqual(mailWorkspaceHost.look?.avatarPalette, AVATAR_COLORS);
  } finally {
    Object.assign(scope, before);
  }
});

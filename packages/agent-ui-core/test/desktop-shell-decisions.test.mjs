import { test } from "node:test";
import assert from "node:assert/strict";
import { mainAppLoader } from "@rightkit/agent-ui-core/lib/shellReady";
import { shownTurnUsage } from "@rightkit/agent-ui-core/lib/usage/turnUsageProjection";
import { keepStoreOrder, paletteShellCommands, runPaletteItem } from "../dist/hooks/palette/usePaletteController.js";
import { reloadPane, resumeAfterCrash } from "../dist/hooks/useCrashRecovery.js";
import { resolvePluginPanel, selectedPluginPanel, selectPluginPanel } from "../dist/hooks/usePluginPanels.js";

test("the palette draws items in store order and runs only the chosen one", () => {
  const ran = [];
  const items = ["b", "a"].map((key) => ({ key, label: key, group: "Views", kind: "view", icon: "file", run: () => ran.push(key) }));
  const rows = paletteShellCommands(items, (icon) => `glyph:${icon}`);
  assert.deepEqual(rows.map((row) => row.id), ["b", "a"]);
  assert.equal(rows[0].icon, "glyph:file");
  assert.deepEqual(keepStoreOrder(rows).map((row) => row.id), ["b", "a"]);
  runPaletteItem(items, "a");
  runPaletteItem(items, "gone");
  assert.deepEqual(ran, ["a"]);
});

test("a reloaded pane gets a new key before the boundary clears", () => {
  const log = [];
  reloadPane((next) => log.push(`key:${next(4)}`), () => log.push("reset"));
  assert.deepEqual(log, ["key:5", "reset"]);
});

test("carrying on forgets the crashed part before the boundary clears", () => {
  const log = [];
  resumeAfterCrash(() => log.push("forget"), () => log.push("reset"));
  assert.deepEqual(log, ["forget", "reset"]);
});

test("a panel draws what its plugin registered, and nothing otherwise", () => {
  const Component = () => null;
  assert.equal(resolvePluginPanel({ id: "p", pluginId: "x" }), null);
  assert.deepEqual(resolvePluginPanel({ id: "p", pluginId: "x", component: Component }), {
    Component,
    props: { pluginId: "x", panelId: "p" },
  });
});

test("a panel is selected before the host hears of it, and is not shown once it has gone", () => {
  const panel = { id: "p", pluginId: "x" };
  const log = [];
  selectPluginPanel(panel, (id) => log.push(`select:${id}`), (chosen) => log.push(`told:${chosen.id}`));
  assert.deepEqual(log, ["select:p", "told:p"]);
  assert.equal(selectedPluginPanel([panel], "p"), panel);
  assert.equal(selectedPluginPanel([], "p"), undefined);
});

test("only the main window fetches the app at once, and reports ready when it has it", async () => {
  let loads = 0;
  let ready = 0;
  const load = async () => { loads += 1; return "app"; };
  const other = mainAppLoader(false, load, () => { ready += 1; });
  assert.equal(loads, 0);
  await other();
  assert.equal(ready, 0);
  const main = mainAppLoader(true, load, () => { ready += 1; });
  assert.equal(loads, 2);
  assert.equal(await main(), "app");
  assert.equal(loads, 2);
  assert.equal(ready, 1);
});

test("supplied turn usage wins, and a turn that counted nothing shows none", () => {
  const usage = { inputTokens: 1, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: 0 };
  assert.equal(shownTurnUsage([], usage), usage);
  assert.equal(shownTurnUsage([], null), null);
  assert.equal(shownTurnUsage([], { ...usage, inputTokens: 0 }), null);
});

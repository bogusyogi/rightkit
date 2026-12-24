import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { goalRunAction } from "@rightkit/agent-ui-components/components/app/composerIsland/useActivityStack";
import {
  ATTENTION_STATE_ORDER,
  SETTABLE_ATTENTION_STATES,
  useAttentionPanel,
} from "@rightkit/agent-ui-components/components/attention/useAttentionPanel";
import { useBotsPane } from "@rightkit/agent-ui-components/components/bots/useBotsPane";
import {
  activeEnvironmentId,
  isScriptRunUnfinished,
} from "@rightkit/agent-ui-components/components/environments/useEnvironmentsPanel";
import { formatRevisionRequest } from "@rightkit/agent-ui-components/components/review/useReviewPane";
import { issueKey, issueLine, sendBackText } from "@rightkit/agent-ui-components/components/run/runFacts";
import {
  executionBackendSelection,
  withExecutionBackend,
} from "@rightkit/agent-ui-components/components/useSidebarSessions";
import { fixedRowWindow, useVirtualRows } from "@rightkit/agent-ui-components/components/useVirtualRows";
import { useComposerMenus } from "@rightkit/agent-ui-components/hooks/composer/useComposerMenus";
import { attestationAge } from "@rightkit/agent-ui-components/hooks/useHarnessStatus";
import { navItemForTab } from "@rightkit/agent-ui-components/components/settings/types";

/** Renders `useHook` once, then once more after each step, and returns what it gave each time. */
function drive(useHook, steps = []) {
  const seen = [];
  renderToStaticMarkup(createElement(function Probe() {
    const [step, setStep] = useState(0);
    seen[step] = useHook();
    if (step < steps.length) {
      steps[step](seen[step]);
      setStep(step + 1);
    }
    return null;
  }));
  return seen;
}

test("fixed rows render a window with overscan and assume a height before measuring", () => {
  assert.deepEqual(fixedRowWindow(1000, 20, 0, 0), { first: 0, last: 64, offset: 0, totalHeight: 20000 });
  assert.deepEqual(fixedRowWindow(1000, 20, 2000, 100), { first: 80, last: 125, offset: 1600, totalHeight: 20000 });
  assert.equal(fixedRowWindow(90, 20, 1600, 400).last, 90);
});

const ROWS = Array.from({ length: 100 }, (_, index) => `row-${index}`);
const keyOf = (row) => row;
const estimate = () => 100;

test("virtual rows leave a gap between rows but none after the last", () => {
  const [rows] = drive(() => useVirtualRows(ROWS, keyOf, estimate, 0, { gap: 10 }));
  assert.deepEqual(rows.virtualItems.slice(0, 3).map((item) => item.start), [0, 110, 220]);
  assert.equal(rows.totalSize, 100 * 100 + 99 * 10);
});

test("rows are virtual only above the threshold", () => {
  assert.equal(drive(() => useVirtualRows(ROWS, keyOf, estimate, 0, { threshold: 100 }))[0].isVirtual, false);
  assert.equal(drive(() => useVirtualRows(ROWS, keyOf, estimate, 0, { threshold: 99 }))[0].isVirtual, true);
});

test("rows inside an outer scroller are windowed by how far they have scrolled past it", () => {
  const box = (top) => ({ getBoundingClientRect: () => ({ top }) });
  const scrollContainerRef = { current: box(50) };
  const seen = drive(
    () => useVirtualRows(ROWS, keyOf, estimate, 0, { scrollContainerRef }),
    [(rows) => { rows.scrollerRef.current = box(-1950); }],
  );
  assert.equal(seen[0].virtualItems[0].index, 0);
  assert.equal(seen[1].virtualItems[0].index, 20);
});

test("only an active goal pauses and only a paused goal resumes", () => {
  assert.deepEqual(["active", "paused", "complete", undefined].map(goalRunAction), ["pause", "resume", null, null]);
});

const menus = (conductorOptions, hasConcreteCatalogModels = false) => () =>
  useComposerMenus({ supportsThinkingLevels: true, conductorOptions, hasConcreteCatalogModels, onDismissMenus: () => {} });

test("the model button leads to settings only when there is no model to choose", () => {
  let asked = 0;
  const press = (unavailable) => (menu) => menu.toggleModelMenu(unavailable, () => { asked += 1; });
  assert.deepEqual(drive(menus([]), [press(true)]).map((menu) => menu.showModelMenu), [false, false]);
  assert.equal(asked, 1);
  assert.deepEqual(drive(menus([]), [press(false), press(true)]).map((menu) => menu.showModelMenu), [false, true, false]);
  assert.equal(drive(menus([], true), [press(true)])[1].showModelMenu, true);
  assert.equal(asked, 1);
});

test("a conductor row is ignored, opens its models or is chosen", () => {
  const off = { kind: "a", available: false, models: [{ id: "m" }] };
  const many = { kind: "b", available: true, models: [{ id: "m" }] };
  const plain = { kind: "c", available: true };
  const chosen = [];
  const press = (option) => (menu) => menu.pressConductor(option, (kind) => chosen.push(kind));
  const seen = drive(menus([off, many, plain]), [press(off), press(many), press(many), press(plain)]);
  assert.deepEqual(seen.map((menu) => menu.expandedConductorKind), [null, null, "b", null, null]);
  assert.deepEqual(chosen, ["c"]);
});

test("attention states run from most urgent, and snoozed cannot be set by hand", () => {
  assert.equal(ATTENTION_STATE_ORDER[0], "needsInput");
  assert.deepEqual(ATTENTION_STATE_ORDER.filter((state) => !SETTABLE_ATTENTION_STATES.includes(state)), ["snoozed"]);
});

test("typed attention limits never go below their minimum", () => {
  const seen = drive(() => useAttentionPanel({ config: null, workspaceRoot: "" }), [
    (panel) => { panel.setPolicyMaxItems("-4"); panel.setPolicyPersistHours("-2"); },
    (panel) => { panel.setPolicyMaxItems("7"); panel.setPolicyPersistHours("0"); },
  ]);
  assert.deepEqual(seen.map((panel) => [panel.policyMaxItems, panel.policyPersistHours]), [[50, 24], [1, 0], [7, 0]]);
});

test("a changed execution backend drops the workspace, and disabled backends are not offered", () => {
  assert.deepEqual(withExecutionBackend({ model: "m", executionBackend: "local", executionWorkspaceId: "w1" }, "docker"), {
    model: "m", executionBackend: "docker", executionWorkspaceId: "",
  });
  const registry = { backends: [{ id: "local", enabled: true }, { id: "docker", enabled: false }] };
  assert.deepEqual(executionBackendSelection(registry, "", []).enabledBackends.map((backend) => backend.id), ["local"]);
  assert.deepEqual(executionBackendSelection(null, "", []).enabledBackends, []);
});

test("creating a bot after editing one starts blank and is saved as new", () => {
  const bot = { id: "b1", name: "Bot", enabled: true };
  const seen = drive(() => useBotsPane({ config: {}, workspaceRoot: "", labels: {} }), [
    (pane) => { pane.setProfile(bot); pane.setTriggerValue("5m"); },
    (pane) => { pane.startEdit(bot); },
    (pane) => { pane.setTriggerValue("9m"); },
    (pane) => { pane.startCreate(); pane.setProfile({ ...bot, enabled: false }); },
  ]);
  assert.deepEqual([seen[2].draft, seen[2].editingExisting, seen[2].triggerValue], [bot, true, ""]);
  assert.deepEqual([seen[4].draft.id, seen[4].editingExisting, seen[4].triggerValue], ["", false, ""]);
  assert.deepEqual(seen.map((pane) => pane.canRun), [false, true, true, true, false]);
});

test("an attestation is stale after a day unless the host sets another limit", () => {
  const hoursAgo = (hours) => new Date(Date.now() - hours * 3_600_000).toISOString();
  assert.equal(attestationAge(hoursAgo(23)).isStale, false);
  assert.equal(attestationAge(hoursAgo(25)).isStale, true);
  assert.equal(attestationAge(hoursAgo(2), 3600).isStale, true);
});

test("a check issue names its place when it has one", () => {
  const issue = { tool: "lint", filePath: "src/a.ts", line: 4, column: null, message: "unused" };
  assert.equal(issueLine(issue), "src/a.ts:4 unused");
  assert.equal(issueLine({ ...issue, line: null }), "src/a.ts unused");
  assert.equal(issueLine({ ...issue, filePath: "" }), "unused");
  assert.equal(issueKey(issue), "lint:src/a.ts:4::unused");
  assert.equal(sendBackText({ detail: "Refused", issues: [issue] }, "Lead"), "Lead\nRefused\n- src/a.ts:4 unused");
});

test("a revision request numbers each comment with its place", () => {
  const comment = { path: "a.ts", anchorOffset: 12, anchorStatus: "exact", body: "Rename this" };
  assert.equal(
    formatRevisionRequest([{ ...comment, lineLabel: "line 3" }, comment], "Lead"),
    "Lead\n\n1. a.ts, line 3 (anchor 12, exact): Rename this\n2. a.ts (anchor 12, exact): Rename this",
  );
});

test("only a supported selection is active, and only an unfinished run can be cancelled", () => {
  const environments = [{ id: "a", runtimeSupported: true }, { id: "b", runtimeSupported: false }];
  assert.deepEqual(["a", "b", null].map((id) => activeEnvironmentId(environments, id)), ["a", null, null]);
  assert.deepEqual(
    ["running", "pending", "failed", "cancelled"].map((state) => isScriptRunUnfinished({ state })),
    [true, true, false, false],
  );
});

test("a tab's nav item comes from the host's list, else that list's first", () => {
  const items = [{ tab: "models", label: "Roles", icon: "code" }, { tab: "mcp", label: "Servers", icon: "server" }];
  assert.equal(navItemForTab("mcp", items), items[1]);
  assert.equal(navItemForTab("skills", items), items[0]);
});

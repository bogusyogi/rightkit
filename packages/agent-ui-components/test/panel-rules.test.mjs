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
import { offersCompaction } from "@rightkit/agent-ui-components/components/app/composerBarHelpers";
import { pasteIntoComposer } from "@rightkit/agent-ui-components/lib/composer/attachmentFiles";
import { composerPromptKey, externalConductorName, modelMenuActions } from "@rightkit/agent-ui-components/hooks/composer/useComposerSelection";
import { conductorRowState, useComposerMenus } from "@rightkit/agent-ui-components/hooks/composer/useComposerMenus";
import { attestationAge, harnessTarget } from "@rightkit/agent-ui-components/hooks/useHarnessStatus";
import { shownAgents } from "@rightkit/agent-ui-components/components/app/composerIsland/useActivityStack";
import { attentionActionBlocked } from "@rightkit/agent-ui-components/components/attention/useAttentionPanel";
import { browserControls } from "@rightkit/agent-ui-components/components/browser/useBrowserPane";
import { deliveryTrustLabel } from "@rightkit/agent-ui-components/components/delivery/useDeliveryPanel";
import { canDecideChanges } from "@rightkit/agent-ui-components/components/review/useReviewPane";
import { agentProgress } from "@rightkit/agent-ui-components/components/run/runFacts";
import { recoveryView, remoteFormExits } from "@rightkit/agent-ui-components/hooks/useRecoveryScreen";
import { templateRowState, useTemplatePicker } from "@rightkit/agent-ui-components/hooks/useTemplatePicker";
import { navItemForTab } from "@rightkit/agent-ui-components/components/settings/types";
import { codeLineNumber } from "@rightkit/agent-ui-components/components/codeLines";
import { useEnvironmentsPanel } from "@rightkit/agent-ui-components/components/environments/useEnvironmentsPanel";
import {
  filesRowElementId,
  filesRowSuffix,
  useLiveFilesTree,
  useStaticFileRow,
  useStaticFilesFilter,
} from "@rightkit/agent-ui-components/components/panels/filesPanelModel";
import { transcriptRowGap, useTranscriptRows } from "@rightkit/agent-ui-components/components/useTranscriptRows";
import { FIXED_ROW_THRESHOLD, useFixedRows, windowsFixedRows } from "@rightkit/agent-ui-components/components/useVirtualRows";
import { LONG_TRANSCRIPT_THRESHOLD, TRANSCRIPT_ROW_ESTIMATE_PX } from "@rightkit/agent-ui-core/lib/performance/longTranscriptRender";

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

test("only a block longer than the threshold is windowed", () => {
  assert.deepEqual([FIXED_ROW_THRESHOLD, FIXED_ROW_THRESHOLD + 1].map(windowsFixedRows), [false, true]);
});

test("windowed rows carry their index in the whole block", () => {
  const scrolled = drive(
    () => useFixedRows(ROWS, 20),
    [(rows) => rows.onScroll({ currentTarget: { scrollTop: 1000 } })],
  );
  assert.deepEqual(scrolled.map((rows) => rows.visible[0]), [{ index: 0, row: "row-0" }, { index: 30, row: "row-30" }]);
});

test("an informational line and a line without a number show none", () => {
  const lines = [{ text: "a", lineNumber: 7 }, { text: "b", lineNumber: 0 }, { text: "c", lineNumber: 7, isInfo: true }, { text: "d" }];
  assert.deepEqual(lines.map(codeLineNumber), [7, 0, "", ""]);
});

const turns = (count) =>
  Array.from({ length: count }, (_, index) => ({ $kind: "user", id: `u${index}`, createdAt: "2026-08-29T00:00:00Z", content: `ask ${index}`, pinned: false }));
const transcript = (messages, density = "normal") =>
  drive(() => useTranscriptRows({ messages, pendingQuestion: null, density }))[0];

test("a short transcript renders every group, unplaced", () => {
  const view = transcript(turns(3));
  assert.equal(view.isVirtual, false);
  assert.deepEqual(view.rows.map((row) => [row.index, row.style, row.ref]), [0, 1, 2].map((index) => [index, undefined, undefined]));
  assert.equal(new Set(view.rows.map((row) => row.key)).size, 3);
});

test("a long transcript is windowed and each row is placed and measured", () => {
  const view = transcript(turns(LONG_TRANSCRIPT_THRESHOLD + 1), "summary");
  assert.equal(view.isVirtual, true);
  assert.equal(view.scrollsItself, true);
  assert.ok(view.rows.length < LONG_TRANSCRIPT_THRESHOLD);
  assert.equal(view.rows[1].style.transform, `translateY(${TRANSCRIPT_ROW_ESTIMATE_PX + 4}px)`);
  assert.equal(typeof view.rows[1].ref, "function");
});

test("the space between transcript rows follows the density", () => {
  assert.deepEqual(["summary", "normal", "verbose"].map(transcriptRowGap), [4, 0, 16]);
});

test("an environment action needs a connection, and use needs a supported runtime", () => {
  const supported = { id: "a", runtimeSupported: true };
  const unsupported = { id: "b", runtimeSupported: false };
  const [offline] = drive(() => useEnvironmentsPanel(null, ""));
  assert.deepEqual([offline.canAct("run", "s1"), offline.canUse("select", supported)], [false, false]);
  const [online] = drive(() => useEnvironmentsPanel({}, ""));
  assert.deepEqual(
    [online.canAct("run", "s1"), online.canUse("test", supported), online.canUse("test", unsupported)],
    [true, true, false],
  );
});

test("a run's log is shown, hidden again, and replaced by another run's", () => {
  const toggle = (id) => (panel) => panel.toggleRunLogs(id);
  const seen = drive(() => useEnvironmentsPanel(null, ""), [toggle("r1"), toggle("r1"), toggle("r1"), toggle("r2")]);
  assert.deepEqual(seen.map((panel) => panel.expandedRunId), [null, "r1", null, "r1", "r2"]);
});

test("draft edits change the named fields, hold the cap at one and edit one trigger", () => {
  const triggers = [{ id: "t1", paused: false }, { id: "t2", paused: false }];
  const bot = { id: "b1", name: "Bot", concurrencyCap: 2, triggers };
  const seen = drive(() => useBotsPane({ config: {}, workspaceRoot: "", labels: {} }), [
    (pane) => pane.startEdit(bot),
    (pane) => pane.editDraft({ name: "Renamed" }),
    (pane) => pane.setDraftConcurrencyCap("0"),
    (pane) => pane.toggleDraftTrigger("t1"),
    (pane) => pane.removeDraftTrigger("t2"),
  ]);
  assert.deepEqual(seen.at(-1).draft, { id: "b1", name: "Renamed", concurrencyCap: 1, triggers: [{ id: "t1", paused: true }] });
});

test("a file row is named by its path and takes its suffix from its name when it has none", () => {
  assert.equal(filesRowElementId("a b/c.ts"), "files-row-a%20b%2Fc.ts");
  assert.equal(filesRowSuffix({ name: "c.ts", suffix: ".py" }), ".py");
  assert.equal(filesRowSuffix({ name: "c.ts" }), ".ts");
});

test("a static tree is empty only once loaded, and otherwise shows its status", () => {
  const view = (props) => drive(() => useStaticFilesFilter(props))[0];
  assert.equal(view({ status: "ready", entries: [] }).view, "empty");
  assert.equal(view({ status: "ready", entries: [{ name: "a" }] }).view, "tree");
  const idle = view({ onOpenWorkspace: () => {} });
  assert.deepEqual([idle.view, idle.status, idle.reason, idle.offersOpenWorkspace], ["status", "idle", null, false]);
  const offered = view({ status: "idle", onOpenWorkspace: () => {} });
  assert.equal(offered.offersOpenWorkspace, true);
  const failed = view({ status: "error", statusMessage: "no", onOpenWorkspace: () => {} });
  assert.deepEqual([failed.view, failed.reason, failed.offersOpenWorkspace], ["status", "no", false]);
});

test("only a static row with children opens", () => {
  const press = (row) => row.toggle();
  const folder = { name: "src", children: [{ name: "a.ts" }] };
  assert.deepEqual(drive(() => useStaticFileRow(folder, ""), [press]).map((row) => row.open), [false, true]);
  assert.deepEqual(drive(() => useStaticFileRow({ name: "a.ts" }, ""), [press]).map((row) => row.open), [false, false]);
});

test("a row's context action copies, or reveals with shift, and a pick closes its picker", () => {
  const done = [];
  const panel = {
    workspaceRoot: "/w",
    config: null,
    onClose() {},
    onActivate: (file) => done.push(["open", file.path]),
    onCopyPath: (path) => done.push(["copy", path]),
    onReveal: (path) => done.push(["reveal", path]),
  };
  const row = { path: "a.ts" };
  const seen = drive(() => useLiveFilesTree(panel), [
    (tree) => { tree.handleContextAction(row, false); tree.handleContextAction(row, true); tree.setQuickOpenOpen(true); tree.setRecentOpen(true); },
    (tree) => tree.pickFromQuickOpen("a.ts"),
    (tree) => tree.pickFromRecent("b.ts"),
  ]);
  assert.deepEqual(done, [["copy", "/w/a.ts"], ["reveal", "/w/a.ts"], ["open", "a.ts"], ["open", "b.ts"]]);
  assert.deepEqual(seen.map((tree) => [tree.quickOpenOpen, tree.recentOpen]), [[false, false], [true, true], [false, true], [false, false]]);
  assert.equal(seen[0].showsTree, false);
});

test("the open button waits for loading, and session actions need a session", () => {
  const idle = { url: "a", selectedSession: "s", loading: false, paused: false };
  assert.deepEqual(browserControls(idle), { canOpen: true, canActOnSession: true, automationAction: "pause" });
  assert.deepEqual(browserControls({ ...idle, loading: true, paused: true }), { canOpen: false, canActOnSession: false, automationAction: "resume" });
  assert.deepEqual(browserControls({ ...idle, url: " ", selectedSession: null }), { canOpen: false, canActOnSession: false, automationAction: "pause" });
});

test("only a user's own template can be moved, exported or deleted", () => {
  assert.deepEqual(templateRowState({ id: "a", builtIn: true }, "a"), { editable: false, moveMenuOpen: false });
  assert.deepEqual(templateRowState({ id: "a", builtIn: false }, "a"), { editable: true, moveMenuOpen: true });
});

test("decisions and attention actions need an engine and nothing in flight", () => {
  assert.deepEqual([[{}, false], [{}, true], [null, false]].map(([config, busy]) => canDecideChanges(config, busy)), [true, false, false]);
  assert.equal(attentionActionBlocked({}, "deeplink", "deeplink"), true);
  assert.equal(attentionActionBlocked({}, "deeplink", "save-policy"), false);
  assert.equal(attentionActionBlocked(null, null, "deeplink"), true);
});

test("unreported trust reads untrusted, and a reply wins over working", () => {
  assert.equal(deliveryTrustLabel(null), "untrusted");
  assert.equal(deliveryTrustLabel({ authority: { trustLabel: "trusted" } }), "trusted");
  assert.deepEqual(agentProgress({ summary: "done", state: "run" }), { reply: "done", working: false });
  assert.deepEqual(agentProgress({ summary: "", state: "run" }), { reply: null, working: true });
  assert.deepEqual(agentProgress({ state: "done" }), { reply: null, working: false });
});

test("the remote form's exits fall back to the older handlers", () => {
  const chooseRemote = () => {};
  const localSetup = () => {};
  const exits = remoteFormExits({ onChooseRemote: chooseRemote, onEnterLocalSetup: localSetup });
  assert.equal(exits.back, chooseRemote);
  assert.equal(exits.useLocal, localSetup);
});

test("sub-agents show only while working, and a concrete model removes the conductor menu", () => {
  assert.deepEqual([shownAgents(["a"], true), shownAgents(["a"], false)], [["a"], []]);
  assert.equal(harnessTarget(undefined, ["first", "second"]), "first");
  assert.equal(harnessTarget("second", ["first", "second"]), "second");
  const option = { kind: "b", available: true, models: [{ id: "m" }] };
  const press = (menu) => menu.setExpandedConductorKind("b");
  const open = drive(menus([option]), [press])[1];
  assert.deepEqual([open.showConductorMenu, open.expandedFlyout], [true, option]);
  const replaced = drive(menus([option], true), [press])[1];
  assert.deepEqual([replaced.showConductorMenu, replaced.expandedFlyout], [false, undefined]);
});

test("recovery offers only what the variant allows and the host can do", () => {
  const offers = (variant, hasRetry, localAvailable) => {
    const view = recoveryView({ variant, hostLabel: "box", hasRetry, localAvailable });
    return [view.serverAddress, view.offersRetry, view.offersLocal];
  };
  assert.deepEqual(offers("remote-unreachable", true, true), ["box", true, true]);
  assert.deepEqual(offers("local-unavailable", false, false), [undefined, false, false]);
  assert.equal(offers("remote-wrong-service", true, true)[1], false);
});

test("a conductor row explains itself only when it cannot be used", () => {
  const option = { kind: "b", available: true, models: [{ id: "m" }], unavailableReason: "stale" };
  assert.deepEqual(conductorRowState(option, "b", "b"), { selected: true, hasModels: true, expanded: true, unavailableReason: null });
  assert.deepEqual(conductorRowState({ ...option, available: false }, "native", "b"), { selected: false, hasModels: false, expanded: false, unavailableReason: "stale" });
});

test("menu picks apply and close, and only a row with models opens its submenu", () => {
  const picked = [];
  const seen = drive(menus([]), [
    (menu) => menu.togglePermissionMenu(),
    (menu) => menu.choosePermissionMode("plan", (mode) => picked.push(mode)),
    (menu) => menu.openConductorModels({ kind: "c", available: true }),
    (menu) => menu.openConductorModels({ kind: "b", available: true, models: [{ id: "m" }] }),
  ]);
  assert.deepEqual(seen.map((menu) => menu.showPermissionMenu).slice(0, 3), [false, true, false]);
  assert.equal(seen.at(-1).expandedConductorKind, "b");
  assert.deepEqual(picked, ["plan"]);
});

test("composer notices and offers", () => {
  assert.deepEqual([[true, true], [false, true], [false, false]].map(([goal, fresh]) => composerPromptKey(goal, fresh)), ["goal", "fresh", "session"]);
  assert.equal(externalConductorName("native", []), null);
  assert.equal(externalConductorName("claude", [{ kind: "claude", label: "Claude" }]), "Claude");
  assert.deepEqual([offersCompaction(() => {}, true), offersCompaction(undefined, true), offersCompaction(() => {}, false)], [true, false, false]);
  const order = [];
  modelMenuActions({ activeConductor: "native", close: () => order.push("close"), onOpenModelSettings: () => order.push("settings") }).openModelSettings();
  assert.deepEqual(order, ["close", "settings"]);
});

test("a disabled composer takes no paste", () => {
  const seen = [];
  const event = { clipboardData: { items: [] } };
  pasteIntoComposer(true, event, () => seen.push("image"), () => seen.push("text"));
  pasteIntoComposer(false, event, () => seen.push("image"), () => seen.push("text"));
  assert.deepEqual(seen, ["text"]);
});

test("export-all needs a template of the user's own", () => {
  const picker = (userTemplates) =>
    drive(() =>
      useTemplatePicker({
        builtInTemplates: [], userTemplates, templateGroups: [], pinnedIds: new Set(), open: false,
        onToggle() {}, onSelect() {}, onCreateGroup() {}, onRenameGroup() {},
      }),
    )[0];
  assert.equal(picker([]).canExportAll, false);
  assert.equal(picker([{ id: "a", name: "A", category: "general", prompt: "" }]).canExportAll, true);
});

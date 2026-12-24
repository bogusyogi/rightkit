import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { classifyShortcutConflicts, settleShortcutRecordingState, updateShortcutRecordingState } from "../dist/components/settings/keyboard/shortcutRecording.js";
import { readShortcutOverrides, SHORTCUT_OVERRIDES_STORAGE_KEY } from "../dist/components/settings/keyboard/shortcutOverrides.js";
import { diagnosticsCardStatusClass, diagnosticsLabel, diagnosticsStatusClass } from "../dist/components/settings/tabs/shared.js";
import { summarizeAppleSync } from "../dist/hooks/useAppleSync.js";
import { readinessOrWarn, telegramReadiness } from "../dist/components/settings/tabs/remote/telegramRules.js";
import CliUpdatePanel from "../dist/components/settings/cliUpdate/CliUpdatePanel.js";
import { largestGpuMemoryMb, localModelVram } from "../dist/components/settings/tabs/models/localModelVram.js";
import { executionBackendSummary } from "../dist/components/settings/tabs/execution/executionBackendSummary.js";
import { executionBackendActions } from "../dist/components/settings/tabs/execution/useExecutionDrafts.js";
import { budgetFieldValue, useBudgetFields, withBudgetField } from "../dist/components/settings/tabs/useBudgetFields.js";
import { pluginFacts } from "../dist/components/settings/tabs/plugins/pluginFacts.js";
import { proposalFacts, skillState } from "../dist/components/settings/tabs/skills/skillViews.js";
import { canSaveLspServers, serversAwaitingApproval } from "../dist/components/settings/lsp/lspServers.js";
import { launchAtLoginState } from "../dist/hooks/useLaunchAtLogin.js";
import { canGrantBrowserConsent } from "../dist/hooks/useBrowserConsent.js";
import { registryHealthState } from "../dist/components/settings/marketplace/registryHealth.js";
import { skillRowState } from "../dist/components/settings/marketplace/skillInstall.js";
import { mcpRowState } from "../dist/components/settings/marketplace/mcpDiscover.js";
import { isToolsetDeleting, toolsetDeleteKey } from "../dist/components/settings/tools/toolsetDraft.js";
import { skillInvocationLabel, verdictOutcome } from "../dist/components/settings/tabs/skills/skillViews.js";
import { consentDomains } from "../dist/hooks/browserConsentStatus.js";
import { chatSmokeResultMessage, probeResultMessage } from "../dist/components/settings/tabs/models/smokeCandidate.js";
const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
function withStorage(entries, run) {
  const values = new Map(Object.entries(entries));
  globalThis.localStorage = {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, String(value)),
    removeItem: (key) => values.delete(key),
    clear: () => values.clear(),
  };
  try {
    return run();
  } finally {
    delete globalThis.localStorage;
  }
}
const empty = { chords: [], livePreview: null, settled: false };
const key = (name, modifiers = {}) => ({
  key: name, code: /^[a-z]$/i.test(name) ? `Key${name.toUpperCase()}` : name,
  repeat: false, isComposing: false, altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, ...modifiers,
});
const down = (state, event) => updateShortcutRecordingState(state, event, "keydown");
test("held modifiers are previewed and cleared on release", () => {
  const pressed = down(empty, key("Control", { ctrlKey: true, shiftKey: true }));
  assert.equal(pressed.livePreview, "mod+shift");
  assert.equal(updateShortcutRecordingState(pressed, key("Control"), "keyup").livePreview, null);
});
test("recording waits after the first chord and settles after the second", () => {
  const first = down(empty, key("s", { ctrlKey: true }));
  const second = down(first, key("p"));
  const third = down(second, key("x"));
  assert.deepEqual([first.chords, first.settled], [["mod+s"], false]);
  assert.deepEqual([second.chords, second.settled], [["mod+s", "p"], true]);
  assert.deepEqual([third.chords, third.settled], [["x"], false]);
});
test("a single chord can be settled by timeout or Confirm", () => {
  const waiting = down(empty, key("s", { ctrlKey: true }));
  assert.deepEqual(settleShortcutRecordingState(waiting), { chords: ["mod+s"], livePreview: null, settled: true });
});
test("at most three keys are recorded, and repeats and IME input are ignored", () => {
  const previous = { chords: ["mod+k"], livePreview: null, settled: false };
  assert.deepEqual(down(previous, key("s", { ctrlKey: true, shiftKey: true })).chords, ["mod+k", "mod+shift+s"]);
  assert.deepEqual(down(previous, key("s", { ctrlKey: true, metaKey: true, shiftKey: true })).chords, ["mod+k"]);
  assert.deepEqual(down(empty, { ...key("k", { ctrlKey: true }), repeat: true }), empty);
  assert.deepEqual(down(empty, { ...key("k", { ctrlKey: true }), isComposing: true }), empty);
});
test("Enter and Escape are recorded and Backspace removes the last chord", () => {
  assert.deepEqual(down(empty, key("Enter")).chords, ["enter"]);
  assert.deepEqual(down(empty, key("Escape")).chords, ["escape"]);
  assert.deepEqual(down({ chords: ["mod+k", "mod+p"], livePreview: null, settled: true }, key("Backspace")), { chords: ["mod+k"], livePreview: null, settled: false });
  assert.deepEqual(down({ chords: ["mod+k"], livePreview: null, settled: false }, key("Backspace")), empty);
});
test("a malformed stored shortcut file is ignored", () => {
  withStorage({ [SHORTCUT_OVERRIDES_STORAGE_KEY]: "not json" }, () => {
    assert.deepEqual(readShortcutOverrides({ open_settings: "mod+comma" }), { open_settings: "mod+comma" });
  });
});
test("pass, warn and block are labelled", () => {
  assert.deepEqual(["pass", "warn", "block"].map(diagnosticsLabel), ["Pass", "Warn", "Block"]);
});
test("warn is never coloured like success or the accent", () => {
  for (const classes of [diagnosticsStatusClass("warn"), diagnosticsCardStatusClass("warn")]) {
    assert.match(classes, /warning/);
    assert.doesNotMatch(classes, /\baccent\b|accent-2/);
  }
});
test("pass is coloured as success and block as danger", () => {
  assert.match(diagnosticsStatusClass("pass"), /accent-2/);
  assert.match(diagnosticsStatusClass("block"), /danger/);
  assert.match(diagnosticsCardStatusClass("pass"), /accent-2/);
  assert.match(diagnosticsCardStatusClass("block"), /danger/);
});
const sync = (over = {}) => ({ keychainSyncEnabled: false, proResolutionEnabled: false, keychainReady: true, keychainDetail: null, consumptionSuppressed: false, proResolutionStatus: "off", supported: true, ...over });
test("Apple sync reports Off, On and the worst failing channel", () => {
  assert.deepEqual(summarizeAppleSync(sync()), { text: "Off", tone: "muted" });
  const on = { keychainSyncEnabled: true, proResolutionEnabled: true, proResolutionStatus: "ok" };
  assert.deepEqual(summarizeAppleSync(sync(on)), { text: "On", tone: "ok" });
  assert.deepEqual(summarizeAppleSync(sync({ ...on, keychainReady: false, keychainDetail: "Missing entitlement" })), { text: "Missing entitlement", tone: "warn" });
  assert.deepEqual(summarizeAppleSync(sync({ proResolutionEnabled: true, proResolutionStatus: "blocked_no_keychain" })), { text: "Waiting on iCloud Keychain", tone: "warn" });
  assert.equal(summarizeAppleSync(sync({ keychainSyncEnabled: true })).tone, "warn");
});
test("a CLI whose status is unavailable says so and offers no install", () => {
  const html = render(CliUpdatePanel, { updates: [{ providerId: "codex", displayName: "Codex CLI", installedVersion: "1.2.3", latestVersion: null, state: "unavailable", canInstall: false, reason: "No latest-version check for this CLI." }] });
  has(html, 'aria-label="CLI updates"', "Status unavailable");
  assert.doesNotMatch(html, /<button[^>]*>[^<]*install/i);
});
test("the largest GPU memory counts, and unreported memory is unknown", () => {
  assert.equal(largestGpuMemoryMb([{ memoryMb: 8192 }, { memoryMb: null }, { memoryMb: 24576 }]), 24576);
  assert.equal(largestGpuMemoryMb([{ memoryMb: null }]), null);
  assert.equal(largestGpuMemoryMb([]), null);
});
test("a model's VRAM target is the recommended size, else the minimum", () => {
  assert.deepEqual(localModelVram({ recommendedVramMb: 12000, minVramMb: 8000, detectedVramMb: 16000 }), { targetMb: 12000, detectedMb: 16000 });
  assert.deepEqual(localModelVram({ recommendedVramMb: null, minVramMb: 8000, detectedVramMb: null }), { targetMb: 8000, detectedMb: null });
  assert.deepEqual(localModelVram({ recommendedVramMb: null, minVramMb: null, detectedVramMb: 0 }), { targetMb: null, detectedMb: null });
});
test("a blocking shortcut conflict hides the milder ones", () => {
  const conflict = (id, kind, customizable = true) => ({ action: { id, customizable }, kind });
  const mild = [conflict("a", "exact"), conflict("b", "contextual-prefix")];
  const free = classifyShortcutConflicts(mild);
  assert.deepEqual([free.blocked, free.exactConflict.action.id, free.contextualPrefixConflict.action.id], [false, "a", "b"]);
  for (const blocking of [conflict("c", "exact", false), conflict("c", "prefix")]) {
    const found = classifyShortcutConflicts([...mild, blocking]);
    assert.deepEqual([found.blocked, found.exactConflict, found.contextualPrefixConflict], [true, undefined, undefined]);
    assert.equal((found.protectedConflict ?? found.prefixConflict).action.id, "c");
  }
});
test("a registry without profiles warns and one without an enabled backend blocks", () => {
  const none = executionBackendSummary(null);
  assert.deepEqual([none.defaultBackend, none.enabledCount, none.profilesStatus, none.enabledStatus], ["local", 0, "warn", "block"]);
  const some = executionBackendSummary({ defaultBackend: "docker", backends: [{ enabled: true }, { enabled: false }], networkProfiles: [{ id: "p" }] });
  assert.deepEqual([some.defaultBackend, some.enabledCount, some.profilesStatus, some.enabledStatus], ["docker", 1, "pass", "pass"]);
});
test("the default backend cannot be disabled and a disabled one cannot become the default", () => {
  const backend = { enabled: true, isDefault: false, enabledPending: false, defaultPending: false };
  assert.deepEqual(executionBackendActions(backend), { canToggleEnabled: true, canSetDefault: true });
  assert.deepEqual(executionBackendActions({ ...backend, isDefault: true }), { canToggleEnabled: false, canSetDefault: false });
  assert.deepEqual(executionBackendActions({ ...backend, enabled: false }), { canToggleEnabled: true, canSetDefault: false });
  assert.deepEqual(executionBackendActions({ ...backend, enabledPending: true, defaultPending: true }), { canToggleEnabled: false, canSetDefault: false });
});
test("clearing a budget field keeps its limit", () => {
  const budget = { perGoalMaxUsd: 5, maxWorkers: 2 };
  assert.deepEqual(withBudgetField(budget, "perGoalMaxUsd", "7.5"), { perGoalMaxUsd: 7.5, maxWorkers: 2 });
  assert.equal(withBudgetField(budget, "maxWorkers", "0").maxWorkers, 0);
  assert.equal(withBudgetField(budget, "perGoalMaxUsd", ""), budget);
  assert.equal(withBudgetField(budget, "perGoalMaxUsd", "abc"), budget);
  assert.equal(budgetFieldValue({ perGoalMaxUsd: Number.NaN }, "perGoalMaxUsd"), 0);
});

test("deleting a budget one character at a time gives back the limit it had", () => {
  for (const [start, inputs] of [[25, ["2", ""]], [0.5, ["0.", "0", ""]]]) {
    let draft = { budget: { perAgentCallMaxUsd: start } };
    const shown = [];
    renderToStaticMarkup(h(function Probe() {
      const [step, setStep] = useState(0);
      const { fieldValue, changeField } = useBudgetFields(draft, (next) => (draft = next));
      shown[step] = fieldValue("perAgentCallMaxUsd");
      if (step < inputs.length) {
        changeField("perAgentCallMaxUsd", inputs[step]);
        setStep(step + 1);
      }
      return null;
    }));
    assert.equal(shown.at(-1), "");
    assert.equal(draft.budget.perAgentCallMaxUsd, start);
  }
});
test("a plugin's posture names the strongest limit it runs under", () => {
  const posture = (sandbox) => pluginFacts({ providesTools: [], providesCommands: [], sandbox }).posture;
  assert.equal(posture(undefined), "restricted");
  assert.equal(posture({ isolation: "metadataOnly", allowAbsoluteEntry: true }), "metadataOnly");
  assert.equal(posture({ isolation: "restrictedSubprocess", allowAbsoluteEntry: true }), "restricted");
  assert.equal(posture({ isolation: "subprocess", allowAbsoluteEntry: true }), "loose");
  assert.equal(posture({ isolation: "subprocess" }), "contained");
});
test("only an idle proposal in the proposed state can be quarantined", () => {
  const can = (status, pendingId) => proposalFacts({ id: "p1", status }, [], [], pendingId).canQuarantine;
  assert.deepEqual([can("proposed", null), can("active", null), can("proposed", "proposal:benchmark:p1")], [true, false, false]);
  assert.equal(proposalFacts(null, [], [], null).canQuarantine, false);
});
test("a skill in use is active, and one out of use shows its lifecycle or disabled", () => {
  assert.equal(skillState({ enabled: true, lifecycle: "approved" }), "active");
  assert.equal(skillState({ enabled: true, active: false, lifecycle: "retired" }), "retired");
  assert.equal(skillState({ enabled: false }), "disabled");
});
test("an unreadable language server file is never saved over", () => {
  const state = { pendingId: null, workspaceRoot: "/repo", configError: null };
  assert.equal(canSaveLspServers(state), true);
  for (const over of [{ configError: "bad json" }, { workspaceRoot: " " }, { pendingId: "save" }]) assert.equal(canSaveLspServers({ ...state, ...over }), false);
  assert.deepEqual(serversAwaitingApproval([{ source: "path" }, { source: "approval-needed" }]), [{ source: "approval-needed" }]);
});
test("a login item waiting for approval counts as registered", () => {
  assert.deepEqual(launchAtLoginState({ supported: true, enabled: false, entry: null, loginItem: "requiresApproval" }), { supported: true, requiresApproval: true, registered: true });
  assert.deepEqual(launchAtLoginState({ supported: true, enabled: false, entry: null }), { supported: true, requiresApproval: false, registered: false });
  assert.equal(launchAtLoginState(null).supported, false);
});
test("browser consent needs a profile and a domain, and no grant in flight", () => {
  const form = { profile: "Default", domains: ["example.com"], pending: false };
  assert.equal(canGrantBrowserConsent(form), true);
  for (const over of [{ profile: "" }, { domains: [] }, { pending: true }]) assert.equal(canGrantBrowserConsent({ ...form, ...over }), false);
});
test("Telegram without a token is blocked, and bindings follow the store rather than their number", () => {
  const status = { tokenConfigured: false, allowedUserCount: 0, longPollRequested: false, bindingStoreReadable: true, bindingCount: 0, runtime: null };
  const readiness = telegramReadiness(status);
  assert.deepEqual([readiness.bot, readiness.bindings, readiness.activeChats], ["block", "pass", "warn"]);
  assert.equal(telegramReadiness({ ...status, tokenConfigured: true }).bot, "warn");
  assert.equal(telegramReadiness({ ...status, tokenConfigured: true, allowedUserCount: 1 }).bot, "pass");
});

test("a registry is unknown until it answers", () => {
  assert.equal(registryHealthState(null), "unknown");
  assert.equal(registryHealthState(undefined), "unknown");
  assert.equal(registryHealthState({ available: true }), "available");
  assert.equal(registryHealthState({ available: false }), "unavailable");
});

test("only a safe, new, idle skill or server can be installed", () => {
  const skill = { id: "a/b/review", skillId: "review" };
  assert.equal(skillRowState(skill, [], null).canInstall, true);
  assert.equal(skillRowState(skill, ["review"], null).canInstall, false);
  assert.equal(skillRowState(skill, [], skill.id).canInstall, false);
  const server = { name: "files", remotes: [], packages: [{ identifier: "@x/files" }] };
  assert.equal(mcpRowState(server, [], "claude", null).canInstall, true);
  assert.equal(mcpRowState(server, [{ args: ["@x/files"] }], "claude", null).canInstall, false);
  assert.equal(mcpRowState(server, [], "claude", "files").canInstall, false);
});

test("the toolset being deleted is the one its key names", () => {
  assert.equal(isToolsetDeleting(toolsetDeleteKey("core"), "core"), true);
  assert.equal(isToolsetDeleting(toolsetDeleteKey("core"), "other"), false);
  assert.equal(isToolsetDeleting(null, "core"), false);
});

test("a skill is named by who may start it, and a proposal by its verdict", () => {
  const labels = { userOnly: "user", model: "model" };
  assert.equal(skillInvocationLabel({ disableModelInvocation: true, trigger: "/x" }, labels), "user");
  assert.equal(skillInvocationLabel({ trigger: "/x" }, labels), "/x");
  assert.equal(skillInvocationLabel({ trigger: "" }, labels), "model");
  assert.equal(verdictOutcome(null), "none");
  assert.equal(verdictOutcome({ passed: true }), "passed");
  assert.equal(verdictOutcome({ passed: false }), "failed");
});

test("a consent without domains covers them all", () => {
  assert.equal(consentDomains({ domains: null }, "all"), "all");
  assert.equal(consentDomains({ domains: ["a.com", "b.com"] }, "all"), "a.com, b.com");
});

test("a probe and a chat smoke say what answered, or why not", () => {
  const probe = { passed: (count, models) => `${count}: ${models}`, noModels: "none", failed: "failed" };
  assert.equal(probeResultMessage({ ok: true, modelCount: 1, models: ["a"] }, probe), "1: a");
  assert.equal(probeResultMessage({ ok: true, modelCount: 0, models: [] }, probe), "0: none");
  assert.equal(probeResultMessage({ ok: false, modelCount: 0, models: [], error: "refused" }, probe), "refused");
  assert.equal(probeResultMessage({ ok: false, modelCount: 0, models: [] }, probe), "failed");
  const chat = { passed: (model, reply) => `${model}: ${reply}`, emptyReply: "empty", failed: "failed" };
  assert.equal(chatSmokeResultMessage({ ok: true, model: "m", responsePreview: "" }, chat), "m: empty");
  assert.equal(chatSmokeResultMessage({ ok: false, model: "m", error: null }, chat), "failed");
});

test("a missing or unknown verdict reads as warn", () => {
  assert.deepEqual(["pass", "warn", "block", "ready", undefined].map(readinessOrWarn), ["pass", "warn", "block", "warn", "warn"]);
});

// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { accountFreshness, elsewhereReading, splitSeen, windowState } from "../src/account-logins-logic.js";
import { chordOf } from "../src/accelerator.js";
import { searchCommands } from "../src/command-catalog.js";
import { keyComputers } from "../src/device-key-sync.js";
import { pushToTalkKeyOf } from "../src/dictation-settings.js";
import { codedError, codedErrorText } from "../src/errors.js";
import { areaName, factsByArea } from "../src/fact-profile.js";
import { parseLauncherConfig, withBlankEntry, withEntry } from "../src/launcher-lists-logic.js";
import { failedSends, useChatSettings, useRowCommand } from "../src/nearby-share-logic.js";
import { bindOwnerKey, deviceOwnerProof, ownerProblem, signOwnerChallenge } from "../src/owner-pin-logic.js";
import { canSaveCorrection, reviewName } from "../src/review-queue.js";
import { listSettingOr, offeredItems, publishedOn } from "../src/rows-logic.js";
import { helperState, phaseProblem } from "../src/service-rows-logic.js";
import { camelChord, camelWords, listWith, orderedWith } from "../src/setting-choices.js";
import { savedApps } from "../src/window-shortcuts-logic.js";

afterEach(cleanup);

it("splits a coded failure, and only the codes asked for", () => {
  expect(codedError("pin_wrong: Try again")).toEqual({ code: "pin_wrong", message: "Try again" });
  expect(codedError("other: x", ["pin_wrong"])).toBeNull();
  expect(codedErrorText(new Error("other: x"), "f", ["pin_wrong"])).toBe("other: x");
  expect(codedErrorText({}, "f")).toBe("f");
  expect(ownerProblem("pin_locked: Wait")).toBe("Wait");
  expect(ownerProblem("disk: full")).toBeNull();
});

it("carries the challenge with the owner's signature and names what else happened", async () => {
  const request = { op: "join", challenge: "c", client: "d" };
  const sig = { r: 1 };
  expect((await signOwnerChallenge(async () => ({ status: "signed", sig: JSON.stringify(sig) }), request)).proof).toEqual({ challenge: "c", sig });
  expect((await signOwnerChallenge(async () => ({ status: "cancelled" }), request)).proof).toBeNull();
  const issue = async () => ({ challenge: "c", client: "d", admit: true });
  const sign = vi.fn(async () => ({ status: "failed", reason: "needs_pin" }));
  expect(await deviceOwnerProof({ issue, sign }, { op: "approve", pairingId: "p" }, "1234")).toEqual({ kind: "needsPin" });
  expect(sign).toHaveBeenCalledWith({ op: "approve:p", challenge: "c", client: "d", admit: true, pin: "1234" });
  expect(await deviceOwnerProof({ issue: async () => { throw new Error(); }, sign }, { op: "join", pairingId: null })).toEqual({ kind: "failed" });
  const neverIssue = vi.fn(issue);
  expect(await deviceOwnerProof({ issue: neverIssue, sign, pinOnly: () => true }, { op: "join", pairingId: null })).toEqual({ kind: "pinOnly" });
  expect(neverIssue).not.toHaveBeenCalled();
  const unreadable = await signOwnerChallenge(async () => ({ status: "signed", sig: "private-bytes" }), request).catch(String);
  expect(unreadable).toContain("unreadable owner signature");
  expect(unreadable).not.toContain("private-bytes");
  expect(await bindOwnerKey({ sign: async () => ({ status: "bound" }), bind: vi.fn() })).toBe(true);
  expect(await bindOwnerKey({ sign: null, bind: () => Promise.reject(new Error()) })).toBe(false);
});

it("says how fresh an account is", () => {
  const now = Date.parse("2026-01-01T12:00:00Z");
  const account = (fields: object) => fields as never;
  expect(accountFreshness(account({ needsRenewal: true, lastError: "x" }), now)).toBeNull();
  expect(accountFreshness(account({ lastError: "x" }), now)).toEqual({ failed: "x", at: null });
  expect(accountFreshness(account({ lastError: "x", lastReadAt: "2026-01-01T11:00:00Z" }), now)).toEqual({ failed: "x", at: now / 1000 - 3600 });
  expect(accountFreshness(account({ lastReadAt: "2026-01-01T10:00:00Z" }), now)).toEqual({ failed: null, age: { unit: "hours", value: 2 } });
  expect(accountFreshness(account({ lastReadAt: "2026-01-01T11:55:00Z" }), now)).toBeNull();
  expect(splitSeen([{ id: "a", active: true }, { id: "b" }, { id: "c", capturedAt: 0 }] as never).unseen.map((a) => a.id)).toEqual(["b"]);
  expect(windowState(undefined)).toEqual({ state: "none", left: null, percent: 0 });
  expect(windowState({ resetsAt: 1, usedFraction: 1.3 } as never)).toEqual({ state: "reset", left: null, percent: 100 });
  expect(windowState({ resetsAt: Date.now() / 1000 + 600, usedFraction: 0.416 } as never)).toMatchObject({ state: "live", percent: 42 });
  expect(elsewhereReading({ id: "a", label: "A", age_seconds: 119, limits: [{ label: "5h", used_percent: 41.6 }] })).toEqual({ limits: [{ label: "5h", percent: 42 }], minutes: 1 });
});

it("names a problem only in the phases asked for", () => {
  expect(phaseProblem("stalled: disk", ["stalled", "paused"])).toBe("stalled: disk");
  expect(phaseProblem("latched: disk", ["stalled", "paused"])).toBeUndefined();
  expect(phaseProblem("running", ["stalled"])).toBeUndefined();
});

it("edits the lists of a page", () => {
  expect(camelWords("followActiveWindow")).toBe("Follow active window");
  expect(camelChord("optionSpace")).toBe("option+Space");
  expect(listWith(["a"], "b", true)).toEqual(["a", "b"]);
  expect(listWith(["a", "b"], "a", false)).toEqual(["b"]);
  expect(orderedWith(["a", "b", "c"], ["c", "a"], "b", true)).toEqual(["a", "b", "c"]);
  expect(listSettingOr("[]", ["x"])).toEqual(["x"]);
  expect(offeredItems([{ id: "a" }, { id: "b" }], ["b"])).toEqual([{ id: "b" }]);
  expect(offeredItems([{ id: "a" }], undefined)).toHaveLength(1);
  expect([publishedOn({ publishedBy: "both" }, "mac"), publishedOn({ publishedBy: "mac" }, "windows"), publishedOn(undefined, "mac")]).toEqual([true, false, false]);
  expect(savedApps(["a", 1])).toEqual([{ id: "a", name: "a" }]);
  expect(savedApps("a")).toEqual([]);
  const config = withBlankEntry(withBlankEntry(parseLauncherConfig(""), "commands"), "commands");
  expect(withEntry(config, "commands", 1, { name: "x" }).commands).toEqual([
    { name: "", keyword: "", command: "", hotkey: "" },
    { name: "x", keyword: "", command: "", hotkey: "" },
  ]);
});

it("reads the small rules of a host page", () => {
  expect([undefined, "enabled", "requiresApproval", "notFound"].map((h) => helperState(h as never).level)).toEqual(["off", "ok", "warn", "off"]);
  expect(keyComputers([{ platform: "ios" }, { platform: "mac" }, { platform: "android" }])).toEqual([{ platform: "mac" }]);
  expect(factsByArea([{ area: "b", id: "1" }, { area: "a", id: "2" }, { area: "b", id: "3" }] as never).map(([area, facts]) => [area, facts.length])).toEqual([["b", 2], ["a", 1]]);
  expect(areaName("money")).toBe("Money");
  expect([reviewName({ id: "7", name: "" }, "None"), reviewName({ id: "7", name: 3 }, "None")]).toEqual(["7", "3"]);
  expect([canSaveCorrection(" ", "a"), canSaveCorrection("a", "a"), canSaveCorrection("b", "a")]).toEqual([false, false, true]);
  expect(pushToTalkKeyOf(null, true)).toEqual({ setting: "mac_push_to_talk_key", key: "ctrl" });
  expect(pushToTalkKeyOf(null, false)).toEqual({ setting: "push_to_talk_key", key: "ralt" });
  expect(chordOf({ key: "k", fallback: "F5" }, { k: "" })).toBe("F5");
  const entries = [{ category: "Edit", description: "Removes a word", phrases: ["scratch that"] }] as never;
  expect([searchCommands(entries, " SCRATCH ").length, searchCommands(entries, "x").length, searchCommands(entries, "").length]).toEqual([1, 0, 1]);
  expect(failedSends({ transfers: [{ id: "a", retryable: true }, { id: "b" }] } as never).map((x) => x.id)).toEqual(["a"]);
});

it("marks the row a command runs for and keeps its error until the next command", async () => {
  const { result } = renderHook(() => useRowCommand());
  await act(async () => { result.current.run(() => Promise.reject("refused"), "a"); });
  expect([result.current.busy, result.current.message]).toEqual([null, "refused"]);
  let done = () => {};
  act(() => result.current.run(() => new Promise<void>((resolve) => { done = resolve; }), "b"));
  expect([result.current.busy, result.current.message]).toEqual(["b", null]);
  await act(async () => done());
  expect(result.current.busy).toBeNull();
});

it("drops the skill report when an install fails, and a refused switch leaves it", async () => {
  const report = { dryRun: false, changes: [] };
  const install = vi.fn().mockResolvedValueOnce(report).mockRejectedValue("no");
  const { result } = renderHook(() => useChatSettings(install));
  await act(async () => result.current.install());
  await act(async () => result.current.send(Promise.reject("off")));
  expect([result.current.report, result.current.message]).toEqual([report, "off"]);
  await act(async () => result.current.install());
  expect([result.current.report, result.current.message, result.current.busy]).toEqual([null, "no", false]);
});

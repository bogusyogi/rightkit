// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { messageOrigin, messageProgress } from "../src/askState.js";
import { evenPoints, seriesSummary, sparkRuns } from "../src/chartGeometry.js";
import { middleEllipsis, sizeBound } from "../src/cleanupScreen.js";
import { canAdmitDevices, joinTokenOf } from "../src/devicesPage.js";
import { useUnhealthyIndex } from "../src/healthReadings.js";
import { elapsed } from "../src/inbox.js";
import { wholePercent } from "../src/levels.js";
import { engineLevel, residentSensors, sensorsKey, stateText, uptimeParts, valueText, type EngineRoot } from "../src/memoryEngine.js";
import { sortOrder } from "../src/monitorModel.js";
import { approvalAnswers } from "../src/needsYou.js";
import { taskStateOf, taskStateText, type TaskState } from "../src/taskRecords.js";
import { useVisibleRead } from "../src/visiblePoll.js";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const words = { none: "None", unreadable: "Unreadable" };

it("reads loosely typed engine values", () => {
  expect(["", null, undefined].map((v) => valueText(v, words))).toEqual(["None", "None", "None"]);
  expect(valueText(false, words)).toBe("false");
  expect(valueText({ a: "x".repeat(300) }, words)).toHaveLength(241);
  const loop: Record<string, unknown> = {};
  loop.self = loop;
  expect(valueText(loop, words)).toBe("Unreadable");
  expect(stateText({ state: "ready", reason: "warm" }, words)).toBe("ready: warm");
  expect(stateText({ state: "ready" }, words)).toBe("ready");
  expect(stateText({ size: 1 }, words)).toBe('{"size":1}');
  expect(uptimeParts(3_725.9)).toEqual({ hours: 1, minutes: 2, seconds: 5 });
  expect(uptimeParts(null)).toBeNull();
  expect(["running", "engine down", "latched: disk", "odd"].map(engineLevel)).toEqual(["ok", "warn", "warn", undefined]);
});

it("tells a root without a resident process from one without sensors", () => {
  const root = (resident: boolean, keys: EngineRoot["sensors"]["keys"]) => ({ sensors: { resident, compileControl: null, keys } }) as unknown as EngineRoot;
  expect(residentSensors(root(false, []))).toBeNull();
  expect(sensorsKey(root(false, []))).toBe("no-resident");
  expect(sensorsKey(root(true, []))).toBe("");
  expect(sensorsKey(root(true, [{ language: "rust", state: "on", tier: "a", lastResult: "" }]))).toBe("rust:on:a");
});

it("folds the spellings of a task state", () => {
  const names = new Proxy({} as Record<TaskState, string>, { get: (_, state) => `<${String(state)}>` });
  expect(["waiting-user", "waiting_user", "waiting_for_user"].map(taskStateOf)).toEqual(Array(3).fill("waitingForUser"));
  expect(taskStateText("error", names)).toBe("<failed>");
  expect(taskStateText("", names)).toBe("<waitingForEngine>");
  expect(taskStateText("half_way-there", names)).toBe("half way there");
  expect(taskStateOf("constructor")).toBeNull();
});

it("hangs a failed send and an unanswered task on their message", () => {
  const failed = { requestId: "m1", prompt: "?", error: "offline" };
  const task = { status: "running", finished: false, answer: null, error: null };
  const message = { message_id: "m1", task_id: "t1", author: { kind: "person" } } as never;
  const state = { pending: [failed], tasks: { t1: task }, replied: new Set<string>() } as never;
  expect(messageProgress(state, message)).toEqual({ failedSend: failed, task });
  expect(messageProgress({ pending: [], tasks: { t1: task }, replied: new Set(["t1"]) } as never, message)).toEqual({ failedSend: undefined, task: undefined });
  const names = { thisDevice: "a", deviceNames: { b: "Desk" } } as never;
  expect(["a", "b", "toString"].map((id) => messageOrigin(names, id))).toEqual([{ kind: "here" }, { kind: "named", name: "Desk" }, { kind: "other" }]);
});

it("takes the token out of a join command only when the command is in front", () => {
  const token = joinTokenOf("app device join");
  expect(token("  app device join   abc ")).toBe("abc");
  expect(token("abc")).toBe("abc");
  expect(token("app device joined abc")).toBe("app device joined abc");
  expect(["mac", "windows", "ios", "windowsphone"].map(canAdmitDevices)).toEqual([true, true, false, false]);
});

it("keeps the last value of a failed visible read", async () => {
  vi.useFakeTimers();
  const read = vi.fn().mockResolvedValueOnce(1).mockRejectedValue("down");
  const { result } = renderHook(() => useVisibleRead<number>(read, 1000));
  await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  expect(result.current).toEqual({ value: 1, failure: null });
  await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
  expect(result.current).toEqual({ value: 1, failure: "down" });
});

it("reports the disk index only while it is unhealthy", async () => {
  vi.useFakeTimers();
  const bad = { state: "unhealthy" as const, reasons: ["lag"], since: 1 };
  const read = vi.fn().mockResolvedValueOnce({ supported: true, volumes: [], health: bad }).mockRejectedValue("down");
  const { result } = renderHook(() => useUnhealthyIndex(read, 1000));
  await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  expect(result.current).toEqual(bad);
  await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
  expect(result.current).toBeNull();
});

it("words small figures", () => {
  expect(middleEllipsis("abcdefghij", 5)).toBe("ab…ij");
  expect(middleEllipsis("abc", 5)).toBe("abc");
  expect(sizeBound([{ partial: true, upper_bound: true }] as never)).toBe("lower");
  expect(sizeBound([{ upper_bound: true }] as never)).toBe("upper");
  expect(sizeBound([])).toBeNull();
  expect([-1, 0.504, 2].map(wholePercent)).toEqual([0, 50, 100]);
  expect([59, 60, 7200, 86_400].map(elapsed)).toEqual([{ unit: "justNow" }, { unit: "minutes", count: 1 }, { unit: "hours", count: 2 }, { unit: "days", count: 1 }]);
  expect([sortOrder("name", "asc"), sortOrder("started", "desc"), sortOrder("name", "desc")]).toEqual(["aToZ", "newest", "zToA"]);
  expect(evenPoints([0, 1], 10, 10)).toHaveLength(2);
});

it("sums up a chart's series and keeps gaps in its line", () => {
  const format = (v: number) => `${v}%`;
  expect(seriesSummary([{ label: "a", values: [null] }], format)).toBeNull();
  expect(seriesSummary([{ label: "a", values: [1, 3, null] }, { label: "b", values: [2] }], format)).toEqual({ latest: "a 3%, b 2%", low: "1%", high: "3%" });
  expect(sparkRuns([{ values: [0, null, 10] }], { width: 100, height: 23, max: 10 })).toEqual([[[[0, 21.5]], [[100, 1.5]]]]);
});

it("signs an approval for the client that asked, and sends no proof with a denial", async () => {
  const answer = vi.fn(async () => "ok");
  const sign = vi.fn(async () => ({ status: "signed", sig: "7" }));
  const texts = { gone: "gone", cancelled: "cancelled", failed: "failed" };
  const answers = approvalAnswers({ answer, signer: () => sign, waiting: async () => ({ items: [{ id: "1", client: "c" }] }) }, texts);
  await answers.approveOwner("1", "d", "once");
  expect(sign).toHaveBeenCalledWith({ op: "approve", challenge: "1", digest: "d", client: "c" });
  expect(answer).toHaveBeenLastCalledWith("1", "d", "once", { method: "sig", sig: 7 });
  await expect(answers.approveOwner("2", "d", "once")).rejects.toThrow("gone");
  await answers.approve("1", "d", "deny", "123");
  expect(answer).toHaveBeenLastCalledWith("1", "d", "deny", {});
});

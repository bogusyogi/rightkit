import { expect, it } from "vitest";
import { deviceLoginsSummary, needsOwner } from "../src/browserLogins.js";
import { chatStatusReading, linkReading } from "../src/chatState.js";
import { movedSummary, reviewProblem } from "../src/duplicateReview.js";
import { canStopAll, guestStanding } from "../src/guestsPage.js";
import { driveLine, drivePanelNotes } from "../src/healthReadings.js";
import { countList, uptimeShown } from "../src/memoryEngine.js";
import { connectedAccounts, shownNetwork } from "../src/overview.js";

it("summarises a device's sign-ins, the problem first", () => {
  expect(deviceLoginsSummary(undefined)).toEqual({ kind: "reading" });
  expect(deviceLoginsSummary({ requests: [], sessions: [], problem: null })).toEqual({ kind: "none" });
  expect(deviceLoginsSummary({ requests: [{} as never], sessions: [{} as never], problem: null })).toEqual({ kind: "open", count: 2 });
  expect(deviceLoginsSummary({ requests: [], sessions: [], problem: { kind: "text", text: "x" } }).kind).toBe("problem");
  expect(needsOwner({ state: "needs-owner" })).toBe(true);
});

it("reads a chat link and the status line", () => {
  const link = { device: "d", ssh: "s", online: false, lastOkMs: null, lastErrorMs: null, lastError: "refused" };
  expect(linkReading(link, 10_000)).toEqual({ online: false, reached: null, problem: "refused" });
  expect(linkReading({ ...link, online: true, lastOkMs: 4_000 }, 10_000)).toEqual({ online: true, reached: { unit: "seconds", count: 6 }, problem: null });
  expect(chatStatusReading(null)).toEqual({ kind: "reading" });
  expect(chatStatusReading({ enabled: false, hubRunning: true, device: "d", chatsHere: 0, links: [] })).toEqual({ kind: "off" });
  expect(chatStatusReading({ enabled: true, hubRunning: false, device: "d", chatsHere: 2, links: [] })).toMatchObject({ kind: "on", hubDown: true });
});

it("lists what a move left behind unless the action itself failed", () => {
  const result = { moved: [{ path: "/a" }], moved_bytes: 4, skipped: [{ path: "/Users/a/x", reason: "open" }] } as never;
  expect(movedSummary(result)).toEqual({ count: 1, bytes: 4, skipped: 1 });
  expect(movedSummary(null)).toBeNull();
  expect(reviewProblem(null, result)).toBe("~/x: open");
  expect(reviewProblem("failed", result)).toBe("failed");
  expect(reviewProblem(null, null)).toBeNull();
});

it("says what is known about a drive", () => {
  const card = { disk: "d", status: "unknown", latest: null } as never;
  expect(driveLine(undefined, true)).toBeNull();
  expect(driveLine({ ...(card as object), disk: null } as never, true)).toEqual({ kind: "notRead" });
  expect(driveLine(card, false)).toEqual({ kind: "installTool" });
  expect(driveLine({ ...(card as object), status: "ok" } as never, true)).toBeNull();
  expect(drivePanelNotes(card, false)).toEqual({ unmatched: false, installTool: true, unavailable: false, lacksMetrics: false });
});

it("orders the small readings", () => {
  expect(guestStanding({ status: "pending" })).toBe("waiting");
  expect(countList({})).toBeNull();
  expect(countList({ a: 1, b: 2 })).toBe("a 1, b 2");
  expect(uptimeShown(3700)).toEqual({ unit: "hours", hours: 1, minutes: 1 });
  expect(uptimeShown(61)).toEqual({ unit: "minutes", minutes: 1, seconds: 1 });
  expect(connectedAccounts([{ connected: true }, { connected: false }])).toHaveLength(1);
  expect(shownNetwork(undefined, [{ netDown: 1, netUp: 2 }])).toEqual({ down: 1, up: 2 });
});

it("offers stop all while a guest is listed or a link is out", () => {
  expect(canStopAll(null, null)).toBe(false);
  expect(canStopAll([], null)).toBe(false);
  expect(canStopAll([{} as never], null)).toBe(true);
  expect(canStopAll([], {} as never)).toBe(true);
});

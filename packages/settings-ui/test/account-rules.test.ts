import { expect, it } from "vitest";
import { accountActions, cachedAt, canForget, claudeColumns, durationStep, standardWindow, type Account, type ClaudeAccount } from "../src/account-logins-logic.js";
import { needsInputMonitoring } from "../src/host-settings.js";
import { rowPresence } from "../src/rows-logic.js";
import { updatesView, type ServiceUpdateLabels, type ServiceUpdateState } from "../src/service-updates-logic.js";
import { windowManagementView } from "../src/window-shortcuts-logic.js";

const account = { id: "p", usesKeychain: true, refusedAccess: true, signInTitle: "Sign in" } as Account;
const claude = { active: false, capturedAt: 5, onDisk: false } as ClaudeAccount;

it("offers each login action only where it applies", () => {
  expect(accountActions(account)).toEqual({ signIn: "Sign in", allowAccess: true, keychainFallback: true, forgetReading: false });
  expect(accountActions({ ...account, summary: "in", keychainFallbackAgreed: true }))
    .toEqual({ signIn: null, allowAccess: true, keychainFallback: false, forgetReading: true });
  expect(accountActions({ ...account, usesKeychain: false, signInTitle: undefined }))
    .toEqual({ signIn: null, allowAccess: false, keychainFallback: null, forgetReading: false });
});

it("dates and forgets only an inactive account", () => {
  expect(cachedAt(claude)).toBe(5);
  expect(cachedAt({ ...claude, active: true })).toBeNull();
  expect(cachedAt({ ...claude, capturedAt: null })).toBeNull();
  expect(canForget(claude)).toBe(true);
  expect(canForget({ ...claude, active: true })).toBe(false);
  expect(canForget({ ...claude, onDisk: undefined })).toBe(false);
});

it("asks for input monitoring only for a habit that is on", () => {
  const host = { accessibility: true, inputMonitoring: false };
  expect(needsInputMonitoring(true, host)).toBe(true);
  expect(needsInputMonitoring(undefined, host)).toBe(false);
  expect(needsInputMonitoring(true, { ...host, accessibility: false })).toBe(false);
  expect(needsInputMonitoring(true, { ...host, inputMonitoring: true })).toBe(false);
});

it("marks a row the host should publish and has not", () => {
  expect(rowPresence({ a: 1 }, "a", undefined, "mac")).toBe("shown");
  expect(rowPresence({}, "a", { publishedBy: "both" }, "mac")).toBe("unpublished");
  expect(rowPresence({}, "a", { publishedBy: "windows" }, "mac")).toBe("hidden");
});

it("offers the previous version except while one installs", () => {
  const words = { updateNoteDownloads: "", updateInstalling: "i", updateNotChecked: "n" } as ServiceUpdateLabels;
  const state: ServiceUpdateState = { current: "2", previous: "1", available: null, lastChecked: null, status: "idle" };
  expect(updatesView(state, words).restore).toBe("1");
  expect(updatesView({ ...state, status: "installing" }, words).restore).toBeNull();
});

it("tells a time left in its two largest units", () => {
  expect(durationStep({ days: 2, hours: 3, minutes: 4 })).toEqual({ unit: "days", days: 2, hours: 3 });
  expect(durationStep({ days: 0, hours: 3, minutes: 4 })).toEqual({ unit: "hours", hours: 3, minutes: 4 });
  expect(durationStep({ days: 0, hours: 0, minutes: 4 })).toEqual({ unit: "minutes", minutes: 4 });
});

it("names its own two columns and picks the weekly window over all models", () => {
  const week = 7 * 24 * 3600;
  const windows = [{ label: "One model", usedFraction: 0.1, resetsAt: 0, seconds: week }, { label: "All models", usedFraction: 0.2, resetsAt: 0, seconds: week }];
  const columns = claudeColumns(windows);
  expect(columns.map((c) => [standardWindow(c.title), c.window?.label])).toEqual([["session", undefined], ["weekly", "All models"]]);
  expect(standardWindow("One model")).toBeNull();
});

it("warns when window management is on without accessibility", () => {
  expect(windowManagementView(true, false, false)).toEqual({ on: true, shown: true, needsAccessibility: true });
  expect(windowManagementView(undefined, false, true)).toEqual({ on: false, shown: true, needsAccessibility: false });
  expect(windowManagementView(false, true, false)).toEqual({ on: false, shown: false, needsAccessibility: false });
});

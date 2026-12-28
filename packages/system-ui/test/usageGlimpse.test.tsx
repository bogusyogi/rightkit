// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { activeRows, rosterRows, type GlimpseSource } from "../src/usageGlimpse.js";
import { UsageGlimpse } from "../src/views/UsageGlimpse.js";

afterEach(cleanup);

const words = {
  title: "Usage", allAccounts: "All accounts", unknown: "Unknown", failed: "Refresh failed", loading: "Loading",
  fiveHour: "5h", weekly: "Week", minutesAgo: (n: number) => `${n}m ago`,
};
const now = Date.parse("2030-01-01T12:00:00Z");

const source = (id: string, login: string): GlimpseSource => ({
  id: "p", name: "Provider", connected: true,
  claudeAccounts: [{ id, name: login, active: true, capturedAt: null, windows: [] }],
});

test("an unread or reset window is unknown, never zero, and an old reading shows its age", () => {
  const [plain] = activeRows([{ id: "a", name: "A", connected: true, lastReadAt: "2030-01-01T11:40:00Z" }], words, now);
  expect(plain).toMatchObject({ windows: [], oldMinutes: 20 });
  const [saved] = rosterRows(
    [{ id: "p", name: "P", connected: true, claudeAccounts: [{ id: "x", name: "X", active: false, capturedAt: now / 1000 - 60, windows: [{ label: "Session", usedFraction: 0.8, seconds: 18000, resetsAt: now / 1000 - 1 }] }] }],
    words,
    now,
  );
  expect(saved).toMatchObject({ windows: [{ label: "5h", percent: null }], oldMinutes: null });
});

test("the list is read only when opened, and an answer for a switched account is dropped", async () => {
  const answers: ((sources: GlimpseSource[]) => void)[] = [];
  const read = vi.fn(() => new Promise<GlimpseSource[]>((resolve) => answers.push(resolve)));
  const view = render(<UsageGlimpse accounts={[source("one", "First")]} words={words} readRoster={read} />);
  expect(read).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: /Usage/ }));
  view.rerender(<UsageGlimpse accounts={[source("two", "Second")]} words={words} readRoster={read} />);
  await act(async () => answers[0]!([source("one", "First")]));
  expect(screen.queryByText("Provider · First")).toBeNull();
  await act(async () => answers[1]!([source("two", "Second")]));
  expect(screen.getByText("Provider · Second")).toBeTruthy();
  fireEvent.keyDown(screen.getByRole("button", { name: /Usage/ }), { key: "Escape" });
  expect(screen.getByRole("button", { name: /Usage/ }).getAttribute("aria-expanded")).toBe("false");
});

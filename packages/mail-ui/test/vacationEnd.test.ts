// The auto-reply's last day.
import test from "node:test";
import assert from "node:assert/strict";
import { setUpStore } from "./storeSetup";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

test("End date covers the whole of that day and is shown as chosen", async () => {
  const scope = globalThis as unknown as { window?: unknown; localStorage?: unknown };
  const before = { window: scope.window, localStorage: scope.localStorage };
  scope.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  scope.window = {
    localStorage: scope.localStorage,
    addEventListener: () => {},
    matchMedia: () => ({ matches: false, addEventListener: () => {} }),
  };
  try {
    await setUpStore();
    const { useAppStore } = await import("../src/store/index");
    const { useVacationSettings } = await import("../src/models/useMailSettings");
    // A static render reads the store's first state.
    const state = useAppStore.getInitialState();
    let vacation = { enableAutoReply: true, startTime: null, endTime: null as string | null };
    Object.assign(state, {
      activeAccount: "me@example.com",
      vacation,
      setVacation: (next: typeof vacation) => void (vacation = next),
    });
    const read = () => {
      let model!: NonNullable<ReturnType<typeof useVacationSettings>>;
      renderToStaticMarkup(createElement(function Probe() {
        model = useVacationSettings()!;
        return null;
      }));
      return model;
    };
    read().setEndDay("2026-03-06");
    assert.equal(Number(vacation.endTime), new Date(2026, 2, 7).getTime());
    Object.assign(state, { vacation });
    assert.equal(read().endDay, "2026-03-06");
  } finally {
    Object.assign(scope, before);
  }
});

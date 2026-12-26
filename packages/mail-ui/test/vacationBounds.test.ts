// The date inputs bound each other: the start is no later than the end day, the end no earlier than the start.
import test from "node:test";
import assert from "node:assert/strict";
import { setUpStore } from "./storeSetup";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

test("Start and end dates bound each other, and are open while unset", async () => {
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
    assert.equal(read().startMax, undefined);
    assert.equal(read().endMin, undefined);

    read().setStartDay("2026-03-05");
    Object.assign(state, { vacation });
    assert.equal(read().endMin, "2026-03-05");
    assert.equal(read().startMax, undefined);

    read().setEndDay("2026-03-06");
    Object.assign(state, { vacation });
    assert.equal(read().startMax, "2026-03-06");
    assert.equal(read().endMin, "2026-03-05");
  } finally {
    Object.assign(scope, before);
  }
});

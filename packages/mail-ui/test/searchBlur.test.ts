// Leaving the search field with nothing typed.
import test from "node:test";
import assert from "node:assert/strict";
import { setUpStore } from "./storeSetup";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

test("leaving the search field unchanged keeps the open conversation", async () => {
  const scope = globalThis as unknown as { window?: unknown; localStorage?: unknown };
  const before = { window: scope.window, localStorage: scope.localStorage };
  scope.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  scope.window = {
    localStorage: scope.localStorage,
    addEventListener: () => {},
    matchMedia: () => ({ matches: false, addEventListener: () => {} }),
    setTimeout: () => 0,
    clearTimeout: () => {},
  };
  try {
    await setUpStore();
    const { useAppStore } = await import("../src/store/index");
    const { useMailSearchBox } = await import("../src/models/useMailSearchBox");
    let leave = () => {};
    renderToStaticMarkup(createElement(function Probe() {
      leave = useMailSearchBox().inputProps.onBlur;
      return null;
    }));
    const openThread = { account_id: "a", thread_id: "t", subject: "Hello" };
    useAppStore.setState({ openThread });
    leave();
    assert.deepEqual(useAppStore.getState().openThread, openThread);
  } finally {
    Object.assign(scope, before);
  }
});

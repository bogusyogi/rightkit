// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, expect, it } from "vitest";
import { configureSystemHost, type SystemHost } from "../src/host.js";
import { SystemLabelsProvider, type SystemLabels } from "../src/labels.js";
import { useStorageScreen } from "../src/storageScreen.js";

afterEach(cleanup);

// Every sentence is its own name; only the engine's answers matter here.
const words: unknown = new Proxy(() => "word", { get: (_target, key) => (key === Symbol.toPrimitive ? () => "word" : words) });

it("says what Undo could not restore", async () => {
  const skipped = [{ path: "/Users/a/Caches/x", reason: "a file with this name is there now" }];
  const answers: Record<string, unknown> = {
    cleanupApply: { activity_id: "run-1", moved_bytes: 1, skipped: [] },
    cleanupRestore: { restored: 0, skipped },
  };
  const client = new Proxy({}, {
    get: (_target, key: string) => () => (key in answers ? Promise.resolve(answers[key]) : new Promise(() => {})),
  });
  configureSystemHost({
    client, apps: client, subscribe: () => new Promise(() => {}), appName: "App", storagePrefix: "test.",
  } as unknown as SystemHost);
  const wrapper = ({ children }: { children?: ReactNode }) =>
    createElement(SystemLabelsProvider, { labels: words as SystemLabels }, children);
  const { result } = renderHook(() => useStorageScreen({ autoScan: false, scanOn: false }), { wrapper });
  await act(async () => result.current.confirmMove());
  await waitFor(() => expect(result.current.undo).not.toBeNull());
  await act(async () => result.current.undoMove());
  await waitFor(() => expect(result.current.error).toContain("a file with this name is there now"));
});

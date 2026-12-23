// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ErrorBoundary } from "../src/app/ErrorBoundary.js";
import { configureTestNotices, testNotices } from "./testNotices.js";

configureTestNotices();

function Crash() {
  throw new Error("render failed");
}

describe("ErrorBoundary", () => {
  afterEach(() => {
    cleanup();
  });

  it("shows a reload action instead of unmounting the whole app surface", () => {
    const original = console.error;
    console.error = vi.fn();
    try {
      render(
        <ErrorBoundary label="Markdown viewer">
          <Crash />
        </ErrorBoundary>,
      );
    } finally {
      console.error = original;
    }
    expect(screen.getByText(testNotices.crashTitle("Markdown viewer"))).toBeTruthy();
    expect(screen.getByRole("button", { name: testNotices.crashReloadLabel("Markdown viewer") })).toBeTruthy();
  });
});

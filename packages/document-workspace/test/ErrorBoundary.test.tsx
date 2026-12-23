// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ErrorBoundary } from "../src/app/ErrorBoundary.js";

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
    expect(screen.getByText("Something went wrong in Markdown viewer")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reload Markdown viewer" })).toBeTruthy();
  });
});

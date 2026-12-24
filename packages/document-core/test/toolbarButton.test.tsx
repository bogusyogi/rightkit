// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Item, TBtn } from "../src/documents/toolbarPrimitives";

afterEach(cleanup);

describe("toolbar buttons", () => {
  it("run on the main mouse button and the keyboard, never on another button", () => {
    let runs = 0;
    const run = () => {
      runs += 1;
    };
    render(
      <>
        <TBtn label="B" title="Bold" onRun={run} />
        <Item title="Item" onRun={run}>Item</Item>
      </>,
    );
    for (const button of [screen.getByRole("button", { name: "Bold" }), screen.getByRole("menuitem")]) {
      runs = 0;
      fireEvent.mouseDown(button, { button: 1 });
      fireEvent.mouseDown(button, { button: 2 });
      expect(runs).toBe(0);
      fireEvent.mouseDown(button, { button: 0 });
      fireEvent.click(button, { detail: 1 });
      expect(runs).toBe(1);
      fireEvent.click(button, { detail: 0 });
      expect(runs).toBe(2);
    }
  });
});

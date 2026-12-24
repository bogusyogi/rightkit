// @vitest-environment jsdom
import { act, cleanup, render, renderHook, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PdfFormPanel } from "../src/documents/pdf/forms/PdfFormPanel.js";
import type { PdfFormField } from "../src/documents/pdf/forms/pdfFormsBridge.js";
import { usePdfFormDrafts } from "../src/documents/pdf/forms/usePdfFormDrafts.js";

afterEach(cleanup);

function textField(name: string, value: string): PdfFormField {
  return {
    name,
    kind: "text",
    value,
    defaultValue: null,
    selected: [],
    checked: null,
    options: [],
    onStates: [],
    readOnly: false,
    required: false,
    multiline: false,
    password: false,
    multiSelect: false,
    editableCombo: false,
    maxLen: null,
    widgetCount: 1,
    label: null,
    widgets: [],
  };
}

/** One listing of the file's fields: a new array with new objects each time. */
const listing = () => [textField("name", "Ada"), textField("city", "Paris")];

function typed() {
  const document = { id: "first" };
  const fields = listing();
  const hook = renderHook(
    (props: { fields: PdfFormField[]; source: unknown }) =>
      usePdfFormDrafts(props.fields, props.source),
    { initialProps: { fields, source: document } },
  );
  act(() => hook.result.current.setValue(fields[0], { kind: "text", text: "Grace" }));
  return { document, hook };
}

const GRACE = [{ name: "name", value: { kind: "text", text: "Grace" } }];

describe("typed form values", () => {
  it("stay unsaved when the same document's fields are listed again", () => {
    const { document, hook } = typed();
    const again = listing();
    hook.rerender({ fields: again, source: document });
    expect(hook.result.current.changed).toEqual(GRACE);
    expect(hook.result.current.valueOf(again[0])).toEqual({ kind: "text", text: "Grace" });

    act(() => hook.result.current.setValue(again[1], { kind: "text", text: "Rome" }));
    expect(hook.result.current.changed).toHaveLength(2);
  });

  it("do not reach another document, nor the file loaded again after its save", () => {
    const { hook } = typed();
    const other = listing();
    hook.rerender({ fields: other, source: { id: "second" } });
    expect(hook.result.current.changed).toEqual([]);
    expect(hook.result.current.valueOf(other[0])).toEqual({ kind: "text", text: "Ada" });
  });

  it("show in Read mode, where they can be saved or discarded but not changed", () => {
    const { hook } = typed();
    const onSave = vi.fn();
    render(
      <PdfFormPanel
        fields={listing()}
        drafts={hook.result.current}
        readOnly
        busy={false}
        error={null}
        onSave={onSave}
      />,
    );
    const input = screen.getByDisplayValue("Grace") as HTMLInputElement;
    expect(input.disabled).toBe(true);
    screen.getByRole("button", { name: "Save form" }).click();
    expect(onSave).toHaveBeenCalledTimes(1);
  });
});

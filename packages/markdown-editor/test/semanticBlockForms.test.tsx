// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { BlockDraftProvider } from "@rightkit/document-core/app/BlockDraftContext";
import { createBlockDraftRegistry } from "@rightkit/document-core/app/blockDrafts";
import { afterEach, describe, expect, it } from "vitest";
import { ProtectedBlockHost } from "../src/documents/markdown/blockEditing/ProtectedBlockHost.js";
import {
  comparisonForm,
  faqForm,
  stepperForm,
  tableForm,
} from "../src/documents/markdown/blockEditing/semantic/semanticBlockForms.js";
import type { BlockKind } from "../src/documents/markdown/blockEditing/types.js";
import { MarkdownDocumentCore } from "../src/documents/markdown/core/MarkdownDocumentCore.js";

afterEach(cleanup);

const TABLE = "| Item | Price |\n| :--- | ----: |\n| Tea | 3 |\n| Milk | 2 |";
const STEPS = "## Setup steps\n\n1. Install the app\n2. Open it\n3. Run it";
const COMPARISON = "### Pros\n\n* fast\n* small\n\n### Cons\n\n* new";
const FAQ = "#### Q: Is it free?\n\nYes.\nFor now.\n\n#### Q: Where?\n\nHere.";

describe("a form writes the block back as it was, but for the edited value", () => {
  it("keeps a table's alignment and spacing", () => {
    const form = tableForm(TABLE);
    expect(form?.write(form.value)).toBe(TABLE);
    const rows = [
      ["Tea", "4"],
      ["a|b", "2"],
    ];
    expect(form?.write({ headers: form.value.headers, rows })).toBe(
      "| Item | Price |\n| :--- | ----: |\n| Tea | 4 |\n| a\\|b | 2 |",
    );
  });

  it("keeps every cell of a row when one is empty or emptied", () => {
    const source = "| a |  |\n|---|---|\n|  | 2 |\n| 3 |  |";
    const form = tableForm(source);
    expect(form?.write(form.value)).toBe(source);
    const rows = [
      ["", ""],
      ["3", "c\\"],
    ];
    expect(form?.write({ headers: ["", ""], rows })).toBe(
      "|  |  |\n|---|---|\n|  |  |\n| 3 |  c\\ |",
    );
  });

  it("keeps a list's heading level and numbers", () => {
    const form = stepperForm(STEPS);
    const steps = ["Install the app", "Start it", "Run it"];
    expect(form?.write({ title: "Setup guide", steps })).toBe(
      "## Setup guide\n\n1. Install the app\n2. Start it\n3. Run it",
    );
    expect(form?.write({ title: null, steps })).toBe("1. Install the app\n2. Start it\n3. Run it");
  });

  it("keeps quotes, dashes and dots as they were typed", () => {
    const source = "| Item | Note |\n| --- | --- |\n| Tea | don't \"wait\" -- go... |\n| Milk | 2 |";
    const form = tableForm(source);
    expect(form?.value.rows[0][1]).toBe("don't \"wait\" -- go...");
    expect(form?.write(form.value)).toBe(source);
  });

  it("adds a heading to a list that had none", () => {
    const form = stepperForm("1) Install the app\n2) Open it\n3) Run it");
    expect(form?.write({ ...form.value, title: "Setup" })).toBe(
      "# Setup\n\n1) Install the app\n2) Open it\n3) Run it",
    );
  });

  it("keeps a comparison's bullets and an answer's lines", () => {
    const comparison = comparisonForm(COMPARISON);
    expect(
      comparison?.write({ ...comparison.value, right: { title: "Cons", items: ["young"] } }),
    ).toBe("### Pros\n\n* fast\n* small\n\n### Cons\n\n* young");
    const faq = faqForm(FAQ);
    expect(faq?.value.items[0]).toEqual({ question: "Is it free?", answer: "Yes.\nFor now." });
    expect(faq?.write(faq.value)).toBe(FAQ);
  });
});

describe("a block that holds more than its form can write is edited as source", () => {
  it.each([
    ["a link", "| Item | Price |\n| --- | --- |\n| [Tea](https://example.com) | 3 |\n| Milk | 2 |"],
    ["bold", "| Item | Price |\n| --- | --- |\n| **Tea** | 3 |\n| Milk | 2 |"],
    ["code", "| Item | Price |\n| --- | --- |\n| `Tea` | 3 |\n| Milk | 2 |"],
    ["no outer bars", "a | b\n--- | ---\n1 | 2\n3 | 4"],
    ["an escaped bar", "| Item | Price |\n| --- | --- |\n| a\\|b | 3 |\n| Milk | 2 |"],
  ])("table with %s", (_what, source) => {
    expect(tableForm(source)).toBeNull();
  });

  it.each([
    ["checkboxes", "## Setup steps\n\n1. [x] Install the app\n2. [ ] Open it\n3. [ ] Run it"],
    ["a link", "## Setup steps\n\n1. Install [the app](https://example.com)\n2. Open it\n3. Run it"],
    ["a nested list", "## Setup steps\n\n1. Install the app\n   - for you\n2. Open it\n3. Run it"],
    ["a second paragraph", "## Setup steps\n\n1. Install the app\n\n   Wait.\n2. Open it\n3. Run it"],
    ["a wrapped step", "## Setup steps\n\n1. Install\nthe app\n2. Open it\n3. Run it"],
  ])("steps with %s", (_what, source) => {
    expect(stepperForm(source)).toBeNull();
  });

  it("comparison and questions with formatting or more than one paragraph", () => {
    expect(comparisonForm(COMPARISON.replace("fast", "**fast**"))).toBeNull();
    expect(comparisonForm(COMPARISON.replace("fast", "[x] fast"))).toBeNull();
    expect(faqForm(FAQ.replace("Here.", "[Here](https://example.com)."))).toBeNull();
    expect(faqForm(FAQ.replace("Here.", "Here.\n\nAnd there."))).toBeNull();
    expect(faqForm(FAQ.replace("Here.", "- Here"))).toBeNull();
  });
});

describe("the block editor", () => {
  function open(
    kind: BlockKind,
    block: string,
    registry = createBlockDraftRegistry(),
    core = MarkdownDocumentCore.create({
      documentId: "/notes.md",
      initialLogicalSource: `Intro.\n\n${block}\n\nEnd.\n`,
    }),
  ) {
    const from = "Intro.\n\n".length;
    render(
      <BlockDraftProvider registry={registry}>
        <ProtectedBlockHost core={core} kind={kind} range={{ from, to: from + block.length }} />
      </BlockDraftProvider>,
    );
    return core;
  }
  const done = () => act(async () => fireEvent.click(screen.getByRole("button", { name: "Done" })));

  it("changes one cell and nothing else in the document", async () => {
    const core = open("richTable", TABLE);
    fireEvent.change(screen.getByDisplayValue("3"), { target: { value: "5" } });
    await done();
    expect(core.snapshot().logicalSource).toBe(
      `Intro.\n\n${TABLE.replace("| 3 |", "| 5 |")}\n\nEnd.\n`,
    );
  });

  it("table grid keeps escaped bars, and shows the source of a table it cannot write back", async () => {
    const core = open("table", "| K | V |\n| --- | :---: |\n| <kbd>A</kbd> | x\\|y |\n| B | 2 |");
    fireEvent.change(screen.getByDisplayValue("2"), { target: { value: "3|4" } });
    await done();
    expect(core.snapshot().logicalSource).toContain(
      "| K | V |\n| --- | :---: |\n| <kbd>A</kbd> | x\\|y |\n| B | 3\\|4 |",
    );
    cleanup();

    const mixed = "| K | V |\n| --- | --- |\nA | 1";
    open("table", mixed);
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe(mixed);
  });

  it("opens an edited draft again with the edit", () => {
    const registry = createBlockDraftRegistry();
    const core = open("richTable", TABLE, registry);
    fireEvent.change(screen.getByDisplayValue("3"), { target: { value: "5" } });
    cleanup();
    open("richTable", TABLE, registry, core);
    expect(screen.queryByDisplayValue("5")).not.toBeNull();
  });

  it("shows the source of a task list and keeps its boxes", async () => {
    const source = "## Setup steps\n\n1. [x] Install the app\n2. [ ] Open it\n3. [ ] Run it";
    const core = open("stepper", source);
    expect(screen.queryByTestId("markdown-stepper-editor")).toBeNull();
    const edited = source.replace("Open it", "Start it");
    fireEvent.change(screen.getByRole("textbox"), { target: { value: edited } });
    await done();
    expect(core.snapshot().logicalSource).toBe(`Intro.\n\n${edited}\n\nEnd.\n`);
  });
});

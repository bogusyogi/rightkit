// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { MarkdownDocumentCore } from "../src/documents/markdown/core/MarkdownDocumentCore.js";
import { MarkdownPropertiesPanel } from "../src/documents/markdown/properties/MarkdownPropertiesPanel.js";

afterEach(cleanup);

const SOURCE = "---\ntitle: Note\ntags: [a, b]\ncount: 3\ndone: true\n---\n\nBody.\n";
const open = () => {
  const core = MarkdownDocumentCore.create({ documentId: "/note.md", initialLogicalSource: SOURCE });
  render(<MarkdownPropertiesPanel core={core} />);
  return core;
};
const save = () => act(async () => fireEvent.click(screen.getByTestId("properties-save")));

it("changes nothing when nothing was edited", async () => {
  const core = open();
  await save();
  expect(core.snapshot().logicalSource).toBe(SOURCE);
});

it("writes the edited property only, keeping the kind of its value", async () => {
  const core = open();
  fireEvent.change(screen.getByDisplayValue("3"), { target: { value: "4" } });
  await save();
  const saved = core.snapshot().logicalSource;
  expect(saved).toContain("count: 4\n");
  expect(saved).toContain("done: true\n");
  expect(saved).not.toContain('"a"');
});

import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import EditedFilesSummary from "../dist/components/workbench/EditedFilesSummary.js";
import QuestionPrompt from "../dist/components/workbench/QuestionPrompt.js";
import { StructuredQuestionCard } from "../dist/components/workbench/StructuredQuestionCard.js";
import ArtifactRowsPanel from "../dist/components/runtime/ArtifactRowsPanel.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};

const files = [
  { filePath: "src/a.ts", additions: 4, deletions: 1, diff: "@@ -1,1 +1,4 @@\n+a" },
  { filePath: "src/b.ts", additions: 2, deletions: 0, diff: "@@ -1,0 +1,2 @@\n+b" },
];

test("no edited-files summary without files", () => {
  assert.equal(render(EditedFilesSummary, { files: [] }), "");
});

test("the edited-files summary starts collapsed with its totals", () => {
  const html = renderToStaticMarkup(h(EditedFilesSummary, { files }, h("div", null, "per-file-detail")));
  has(html, "2 files edited", "+6", "-1", 'aria-expanded="false"', 'aria-label="Expand 2 files edited"');
  lacks(html, "per-file-detail");
});

test("Review and Undo are disabled without handlers", () => {
  const html = render(EditedFilesSummary, { files });
  for (const label of ["Review edited files", "Undo edited files"]) {
    assert.match(html, new RegExp(`aria-label="${label}"[^>]*disabled=""`));
  }
});

test("one edited file is singular", () => {
  has(render(EditedFilesSummary, { files: [files[0]] }), "1 file edited");
});

const questions = [
  { header: "Approach", question: "Which approach?", multiSelect: false, options: [{ label: "Option A", description: "first option" }] },
  { header: "Checks", question: "Which checks?", multiSelect: true, options: [{ label: "Unit", description: "fast checks" }] },
];

test("the question prompt is a named dialog with radios and checkboxes, and waits for answers", () => {
  const html = render(QuestionPrompt, { questions, onSubmit: noop });
  has(html, 'role="alertdialog"', "A question for you", 'type="radio"', 'type="checkbox"', "Option A", "Unit");
  assert.match(html, /<button type="submit"[^>]*disabled=""/);
});

test("an empty question set shows no prompt", () => {
  assert.equal(render(QuestionPrompt, { questions: [], onSubmit: noop }), "");
});

const card = (list) => render(StructuredQuestionCard, { questionId: "q-42", questions: list, onSubmit: noop, onCancel: noop });

test("a single-select question offers radios and an Other choice", () => {
  has(card([questions[0]]), 'type="radio"', "Option A", "Other");
});

test("a multi-select question offers checkboxes", () => {
  has(card([{ ...questions[0], multiSelect: true }]), 'type="checkbox"', "Option A");
});

test("every question of a multi-question prompt is shown", () => {
  has(card(["first?", "second?", "third?"].map((question, index) => ({ ...questions[0], question, header: `Q${index + 1}` }))), "first?", "second?", "third?");
});

test("an empty artifact list says so and invents no artifact", () => {
  const html = render(ArtifactRowsPanel, { artifacts: [] });
  has(html, "No artifacts yet");
  lacks(html, 'data-testid="artifact-row-');
});

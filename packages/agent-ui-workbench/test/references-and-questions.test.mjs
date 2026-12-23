import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import EditedFilesSummary from "../dist/components/workbench/EditedFilesSummary.js";
import QuestionPrompt from "../dist/components/workbench/QuestionPrompt.js";
import { StructuredQuestionCard } from "../dist/components/workbench/StructuredQuestionCard.js";
import ReferenceChip from "../dist/components/workbench/references/ReferenceChip.js";
import ReferenceChipStrip from "../dist/components/workbench/references/ReferenceChipStrip.js";
import ImageGallery from "../dist/components/workbench/references/ImageGallery.js";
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

const provenance = { source: "test", createdAt: "2026-07-20T00:00:00Z", trust: "workspaceTrusted" };
const reference = (over = {}) => ({
  id: "ref-1", kind: "workspace_file", destination: "/tmp/foo.txt", mime: "text/plain", filename: "foo.txt",
  sizeBytes: 2048, provenance, actions: ["open", "preview"], ...over,
});
const chip = (over, props = {}) => render(ReferenceChip, { reference: reference(over), onRemove: noop, compact: false, ...props });

test("a reference chip shows name, kind, size and type", () => {
  const html = chip({ sizeBytes: 4096 });
  has(html, "foo.txt", "workspace_file", "text/plain");
  assert.match(html, /4\.0\s*KB/);
});

test("a lost reference shows its error", () => {
  has(chip({ error: "image bytes lost on restart — re-attach to resend" }), 'data-reference-error="true"', "image bytes lost");
});

test("a healthy reference shows no error", () => {
  lacks(chip(), 'data-reference-error="true"');
});

test("a reference offers only its allowed actions", () => {
  const html = chip({ actions: ["preview"] }, { onAction: noop });
  has(html, 'aria-label="Preview foo.txt"');
  lacks(html, 'aria-label="Open foo.txt"');
});

test("a compact chip keeps only the thumbnail and remove control", () => {
  const html = chip({}, { compact: true });
  has(html, 'aria-label="Remove foo.txt"');
  lacks(html, ">workspace_file<");
});

test("a chip without a filename shows the destination", () => {
  has(chip({ filename: undefined, destination: "https://example.com/foo" }), "https://example.com/foo");
});

test("repository and skill chips are not described as files", () => {
  for (const [kind, label] of [["repository", "stablyai/orca"], ["skill", "Blueprint"]]) {
    const html = chip({ kind, filename: label, destination: "@blueprint", sizeBytes: undefined, mime: undefined, actions: [] });
    has(html, `aria-label="Reference ${label}"`, `data-reference-kind="${kind}"`);
    lacks(html, "workspace_file");
  }
});

const strip = (props) => render(ReferenceChipStrip, { references: [reference()], onRemove: noop, ...props });

test("an empty reference strip renders nothing", () => {
  assert.equal(strip({ references: [] }), "");
});

test("the composer strip lists one chip per reference", () => {
  const html = strip({ references: ["a", "b", "c"].map((id) => reference({ id })) });
  has(html, 'data-reference-strip-mode="composer"');
  assert.equal((html.match(/<li>/g) ?? []).length, 3);
});

test("the strip takes a supplied label", () => {
  has(strip({ ariaLabel: "Attached files" }), 'aria-label="Attached files"');
});

const image = (id) => reference({ id, kind: "image", destination: `${id}.png`, filename: `${id}.png`, mime: "image/png" });

test("no gallery without image references", () => {
  assert.equal(render(ImageGallery, { references: [] }), "");
  assert.equal(render(ImageGallery, { references: [reference({ kind: "generated_document" })] }), "");
});

test("the gallery has one thumbnail per image", () => {
  const html = render(ImageGallery, { references: ["a", "b", "c"].map(image) });
  assert.equal((html.match(/aria-label="Open /g) ?? []).length, 3);
});

test("images past the visible limit are counted", () => {
  const html = render(ImageGallery, { references: Array.from({ length: 9 }, (_, index) => image(`img-${index}`)) });
  assert.match(html, /aria-label="\d+ more image references"/);
});

test("an empty artifact list says so and invents no artifact", () => {
  const html = render(ArtifactRowsPanel, { artifacts: [] });
  has(html, "No artifacts yet");
  lacks(html, 'data-testid="artifact-row-');
});

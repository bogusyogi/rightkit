import { test, beforeEach, after } from "node:test";
import assert from "node:assert/strict";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
};
const { rankComposerCompletions, rankMentionCompletions, rankSkillCompletions } = await import(
  "@rightkit/agent-ui-core/lib/composer/completionRanking"
);
const { clampComposerRows, composerMaxHeight, insertedTextBetween, isComposerComposing, shouldSubmitComposerEnter, writeComposerValue } =
  await import("@rightkit/agent-ui-core/lib/composer/editorProjection");
const { compilePrompt, EMPTY_FIELDS } = await import("@rightkit/agent-ui-core/lib/promptTemplates/compilePrompt");
const { BUILT_IN_ROLES, mergeRoles, validateCustomRole } = await import("@rightkit/agent-ui-core/lib/promptTemplates/roles");
const { BUILT_IN_STYLES, mergeStyles, validateCustomStyle } = await import("@rightkit/agent-ui-core/lib/promptTemplates/styles");
const { BUILT_IN_TEMPLATES, TEMPLATE_CATEGORIES } = await import("@rightkit/agent-ui-core/lib/promptTemplates/templates");
const { createSkillReference, githubRepositoryIdentity } = await import("@rightkit/agent-ui-core/lib/types/references");
const { useComposerStore } = await import("@rightkit/agent-ui-core/state/composerStore");
const { useReferenceStore } = await import("@rightkit/agent-ui-core/state/referenceStore");

beforeEach(() => {
  values.clear();
  useComposerStore.setState({ composer: "", promptHistory: [], promptHistoryIndex: null, promptHistoryDraft: "", attachments: [] });
  useReferenceStore.setState({ references: [], restoreError: null });
});
after(() => {
  delete globalThis.localStorage;
});

const command = (name) => ({ name, usage: `/${name}`, description: "" });
const skill = (slug, extra = {}) => ({ slug, name: slug, description: "", enabled: true, valid: true, priority: 0, ...extra });
const slugs = (items) => items.map((item) => item.skill.slug);
const composer = () => useComposerStore.getState();

test("an exact command match ranks above an earlier prefix match and non-matches drop", () => {
  const result = rankComposerCompletions([command("research-notes"), command("zzz"), command("research")], [], "research");
  assert.deepEqual(result.map((item) => item.command.name), ["research", "research-notes"]);
});

test("equally scored commands keep catalog order", () => {
  const result = rankComposerCompletions([command("ab-two"), command("ab-one")], [], "ab");
  assert.deepEqual(result.map((item) => item.command.name), ["ab-two", "ab-one"]);
});

test("bare skill browsing ranks by usage", () => {
  const result = rankSkillCompletions([skill("docx"), skill("research"), skill("work")], "", {
    skillUsage: { research: { usage: 60 }, work: { usage: 172 } },
  });
  assert.deepEqual(slugs(result), ["work", "research", "docx"]);
});

test("a typed skill search ranks by match, not usage", () => {
  const result = rankSkillCompletions([skill("research-paper-writing"), skill("research")], "research", {
    skillUsage: { "research-paper-writing": { usage: 500 } },
  });
  assert.deepEqual(slugs(result), ["research", "research-paper-writing"]);
});

test("a typed skill search still finds an unused bundled skill that browsing prunes", () => {
  const options = { pruneUnusedBuiltins: true, skillUsage: { docx: { usage: 0, origin: "bundled" } } };
  assert.deepEqual(slugs(rankSkillCompletions([skill("docx")], "", options)), []);
  assert.deepEqual(slugs(rankSkillCompletions([skill("docx")], "docx", options)), ["docx"]);
});

test("a skill the command catalog already exposes is not listed twice", () => {
  const result = rankComposerCompletions([command("work")], [skill("work"), skill("other")], "");
  assert.deepEqual(result.map((item) => item.key), ["command:work", "skill:other"]);
});

test("mentions keep their metadata and source order on ties", () => {
  const mention = (name) => ({ kind: "file", label: name, detail: `src/${name}`, insertText: `@${name}`, path: `src/${name}` });
  const mentions = [mention("App-b.tsx"), mention("App-a.tsx")];
  const result = rankMentionCompletions(mentions, "app");
  assert.equal(result[0].mention, mentions[0]);
  assert.equal(result[1].mention, mentions[1]);
  assert.equal(result[0].kind, "mention");
});

test("inserted text is reported for typing, replacement and deletion", () => {
  assert.equal(insertedTextBetween("abc", "abXc"), "X");
  assert.equal(insertedTextBetween("abc", "aZ"), "Z");
  assert.equal(insertedTextBetween("abc", "ac"), "");
});

test("Enter submits, but not with Shift or during IME composition", () => {
  const enter = { key: "Enter", shiftKey: false, isComposing: false, keyCode: 13 };
  assert.equal(shouldSubmitComposerEnter(enter), true);
  assert.equal(shouldSubmitComposerEnter({ ...enter, shiftKey: true }), false);
  assert.equal(shouldSubmitComposerEnter({ ...enter, isComposing: true }), false);
  assert.equal(isComposerComposing({ isComposing: false, keyCode: 229 }), true);
});

test("an outside value is not written during composition, then lands with the caret at the end", () => {
  let caret = null;
  const input = { value: "ime draft", setSelectionRange: (start, end) => (caret = [start, end]) };
  assert.equal(writeComposerValue(input, "parent echo", true), false);
  assert.equal(input.value, "ime draft");
  assert.equal(writeComposerValue(input, "parent echo", false), true);
  assert.equal(input.value, "parent echo");
  assert.deepEqual(caret, [11, 11]);
});

test("composer rows are clamped and the max height follows the line height", () => {
  assert.equal(clampComposerRows(0, 8), 1);
  assert.equal(clampComposerRows(12, 8), 8);
  assert.equal(composerMaxHeight(8, 22), "calc(8 * 22px)");
});

test("remembered prompts are trimmed, unique and newest first", () => {
  composer().rememberPrompt(" first prompt ");
  composer().rememberPrompt("second prompt");
  composer().rememberPrompt("first prompt");
  assert.deepEqual(composer().promptHistory, ["first prompt", "second prompt"]);
});

test("leaving prompt history restores the draft", () => {
  composer().rememberPrompt("older");
  composer().rememberPrompt("newer");
  composer().changeComposer("draft in progress");
  composer().navigateHistory(-1);
  assert.equal(composer().composer, "newer");
  composer().navigateHistory(-1);
  assert.equal(composer().composer, "older");
  composer().navigateHistory(1);
  composer().navigateHistory(1);
  assert.equal(composer().composer, "draft in progress");
  assert.equal(composer().promptHistoryIndex, null);
});

test("removing an attachment leaves the text and the other attachment", () => {
  const second = { type: "image", data: "two", mimeType: "image/jpeg" };
  composer().changeComposer("keep me");
  composer().addAttachments([{ type: "image", data: "one", mimeType: "image/png" }, second]);
  composer().removeAttachment(0);
  assert.equal(composer().composer, "keep me");
  assert.deepEqual(composer().attachments, [second]);
});

test("clearing the composer clears its typed references", () => {
  useReferenceStore.getState().addReferences([
    { id: "skill:audit", kind: "skill", destination: "@audit", provenance: { source: "composer", createdAt: "2026-07-21T00:00:00Z", trust: "workspaceTrusted" } },
  ]);
  composer().changeComposer("run it");
  composer().clear();
  assert.equal(composer().composer, "");
  assert.deepEqual(useReferenceStore.getState().references, []);
});

test("clearing the composer leaves prompt history", () => {
  composer().rememberPrompt("older");
  composer().changeComposer("draft in progress");
  composer().navigateHistory(-1);
  composer().clear();
  assert.equal(composer().promptHistoryIndex, null);
  assert.equal(composer().promptHistoryDraft, "");
  composer().navigateHistory(1);
  assert.equal(composer().composer, "");
});

test("a prompt compiles its sections in a fixed order", () => {
  const fields = { ...EMPTY_FIELDS, roleIds: ["debugger"], task: " T ", scope: "S", constraints: "C", styleSelections: [{ id: "concise", level: 3 }], style: "St" };
  const sections = compilePrompt(fields, BUILT_IN_ROLES, BUILT_IN_STYLES).split("\n\n");
  assert.deepEqual(sections.map((section) => section.split(":")[0]), ["**Role", "**Task", "**Scope", "**Constraints", "**Style"]);
});

test("blank prompt fields are left out", () => {
  assert.equal(compilePrompt({ ...EMPTY_FIELDS, task: "  ", scope: " " }, BUILT_IN_ROLES, BUILT_IN_STYLES), "");
  assert.equal(
    compilePrompt({ ...EMPTY_FIELDS, task: "Do it", style: "Be concise" }, BUILT_IN_ROLES, BUILT_IN_STYLES),
    "**Task:** Do it\n\n**Style:** Be concise",
  );
});

test("the built-in templates have unique ids, known categories and known recommendations", () => {
  assert.equal(BUILT_IN_TEMPLATES.length, 108);
  assert.equal(new Set(BUILT_IN_TEMPLATES.map((template) => template.id)).size, 108);
  for (const template of BUILT_IN_TEMPLATES) {
    assert.equal(template.builtIn, true, template.id);
    assert.ok(Object.hasOwn(TEMPLATE_CATEGORIES, template.category), template.id);
    assert.ok(template.recommendedRoles.every((id) => BUILT_IN_ROLES.some((role) => role.id === id)), template.id);
    assert.ok(template.recommendedStyles.every((style) => BUILT_IN_STYLES.some((known) => known.id === style.id)), template.id);
  }
});

test("a template's recommended roles are applied and every template compiles", () => {
  const debug = BUILT_IN_TEMPLATES.find((template) => template.id === "debug-root-cause");
  assert.deepEqual(debug.recommendedRoles, ["debugger", "backend-eng"]);
  for (const template of BUILT_IN_TEMPLATES) {
    const fields = { ...EMPTY_FIELDS, ...template.fields, roleIds: template.recommendedRoles, styleSelections: template.recommendedStyles };
    assert.ok(compilePrompt(fields, BUILT_IN_ROLES, BUILT_IN_STYLES), template.id);
  }
});

const instruction = (id) => BUILT_IN_ROLES.find((role) => role.id === id).systemInstruction;

test("one role is used verbatim and an unknown one is skipped", () => {
  assert.equal(mergeRoles([], BUILT_IN_ROLES), "");
  assert.equal(mergeRoles(["debugger", "missing"], BUILT_IN_ROLES), instruction("debugger"));
});

test("several roles open with an Oxford comma list", () => {
  const merged = mergeRoles(["debugger", "backend-eng", "architect"], BUILT_IN_ROLES);
  assert.ok(merged.includes("You are an Expert Debugger, Senior Backend Engineer, and Software Architect."));
});

test("a capability shared by two roles is written once", () => {
  const role = (id, label) => ({ id, label, systemInstruction: `You are a ${label} with expertise in testing.`, builtIn: false });
  const merged = mergeRoles(["a", "b"], [role("a", "Role A"), role("b", "Role B")]);
  assert.equal(merged.match(/expertise in testing/gi).length, 1);
});

test("a custom role needs a label no other role has", () => {
  const check = (label) => validateCustomRole({ label, systemInstruction: "You are unique." }, BUILT_IN_ROLES).valid;
  assert.equal(check(""), false);
  assert.equal(check("expert debugger"), false);
  assert.equal(check("Unique"), true);
});

test("the built-in styles have unique ids and five levels each", () => {
  assert.equal(BUILT_IN_STYLES.length, 14);
  assert.equal(new Set(BUILT_IN_STYLES.map((style) => style.id)).size, 14);
  for (const style of BUILT_IN_STYLES) assert.equal(style.levels.length, 5, style.id);
});

test("style levels are picked, clamped and unknown styles skipped", () => {
  const concise = BUILT_IN_STYLES.find((style) => style.id === "concise");
  assert.equal(mergeStyles([], BUILT_IN_STYLES), "");
  assert.equal(mergeStyles([{ id: "concise", level: 1 }], BUILT_IN_STYLES), concise.levels[0]);
  assert.equal(mergeStyles([{ id: "concise", level: 10 }, { id: "unknown", level: 1 }], BUILT_IN_STYLES), concise.levels[4]);
});

test("a custom style needs a label no other style has", () => {
  const check = (label) => validateCustomStyle({ label, levels: ["a", "b", "c", "d", "e"] }, BUILT_IN_STYLES).valid;
  assert.equal(check(""), false);
  assert.equal(check("concise"), false);
  assert.equal(check("Unique"), true);
});

test("only a GitHub repository root is recognized", () => {
  assert.deepEqual(githubRepositoryIdentity("https://github.com/acme/widget.git?tab=readme"), {
    owner: "acme",
    repository: "widget",
    label: "acme/widget",
  });
  assert.equal(githubRepositoryIdentity("https://github.com/acme/widget/issues"), null);
  assert.equal(githubRepositoryIdentity("javascript://github.com/acme/widget"), null);
  assert.equal(githubRepositoryIdentity("https://github.com.evil.test/acme/widget"), null);
});

test("a skill reference keeps the same identity across creation times", () => {
  const source = { slug: "blueprint", name: "Blueprint", path: "/skills/blueprint/SKILL.md" };
  const first = createSkillReference(source, "2026-07-21T00:00:00Z");
  const second = createSkillReference(source, "2026-07-21T00:01:00Z");
  assert.equal(first.id, "skill:blueprint");
  assert.equal(second.id, first.id);
  assert.equal(first.destination, "@blueprint");
});

test("a malformed skill slug makes no reference", () => {
  assert.equal(createSkillReference({ slug: "../skill", name: "Unsafe" }), null);
  assert.equal(createSkillReference({ slug: "a", name: "Too short" }), null);
});

import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";

const read = (file) => fs.readFileSync(new URL(`../src/${file}`, import.meta.url), "utf8").replace(/\r\n/g, "\n");
const names = (...values) => values.map((value) => new RegExp(value));

// What the host's screens rely on in these hooks: [rule, file under src/, patterns].
const RULES = [
  ["recipes", "hooks/runtime/useRecipesRuntime.ts", [
    ...names(
      "DEFAULT_RECIPE_DRAFT", "RecipeScheduleDraft", "validateRecipeDraft", "installRecipeDraft", "installRecipeFromFile",
      "installRecipeFromUrl", "openRecipeDeeplink", "openRecipeSchedule", "scheduleSelectedRecipe", "recipeUrlDraft",
      "renderSelectedRecipe", "runSelectedRecipe", "recipeDefaultParams", "defaultRecipeScheduleDraft",
    ),
    /setRecipeScheduleOpen\(true\)/,
    /scheduleRecipe\(config, selectedRecipeId/,
  ]],
  ["recipes", "hooks/useRuntimeAggregates.ts", [/useRecipesRuntime/, /recipesRuntime\.loadRecipes\(\)/]],
  ["recipes", "hooks/app/useAppShellActions.ts", [/extensions: \["json", "yaml", "yml"\]/]],

  ["specs", "hooks/runtime/useSpecsRuntime.ts", names(
    "listSpecs\\(config", "createRuntimeSpec", "addTaskToSelectedSpec", "analyzeSelectedSpec", "clarifySelectedSpec",
    "planSelectedSpec", "checklistSelectedSpec", "implementSelectedSpec", "specConstitutionDecisions",
    "recordSelectedSpecConstitutionDecision", "loadSpecDetail", "specTaskDraft",
  )],

  ["session export", "hooks/app/useAppSessionActions.ts", [
    /getTranscript,/,
    /sessionExportPending/,
    /async function exportSessionMarkdown\(\)/,
    /renderTranscriptMarkdown\(selected,/,
    /downloadTextFile\(/,
  ]],
  ["session export", "components/app/sessionExport.ts", [
    /\$\{hostAppName\(\)\} session export/,
    /markdownMessageSection\(\s*"User"/,
    /markdownMessageSection\(\s*hostOption\("assistantExportLabel"\)/,
    /markdownMessageSection\(\s*"Compaction"/,
  ]],
];

const holds = (text, patterns) => {
  for (const pattern of patterns) assert.match(text, pattern);
};

for (const [rule, file, patterns] of RULES) {
  test(`${rule}: ${file}`, () => holds(read(file), patterns));
}

test("every rule in the table fails on a file without what it asks for", () => {
  for (const [rule, file, patterns] of RULES) {
    assert.ok(patterns.length > 0, `${rule}: ${file} asks for nothing`);
    for (const pattern of patterns) assert.throws(() => holds("", [pattern]), assert.AssertionError, `${rule}: ${file} ${pattern}`);
  }
});

const deeplinkOnlyFills = (hook) => {
  const body = hook.slice(
    hook.indexOf("const openRecipeDeeplink = useCallback("),
    hook.indexOf("const openRecipeSchedule = useCallback("),
  );
  assert.ok(body.length > 200);
  assert.doesNotMatch(body, /runRecipe\s*\(/);
  assert.match(body, /press Run to run it/);
  assert.match(body, /setRecipeParamsDraft\(JSON\.stringify\(parsed\.params/);
};

test("a recipe deep link fills the form and never runs the recipe by itself", () => {
  const hook = read("hooks/runtime/useRecipesRuntime.ts");
  deeplinkOnlyFills(hook);
  const running = hook.replace("const openRecipeDeeplink = useCallback(", "const openRecipeDeeplink = useCallback( runRecipe(config);");
  assert.throws(() => deeplinkOnlyFills(running), assert.AssertionError);
  assert.throws(() => deeplinkOnlyFills(""), assert.AssertionError);
});

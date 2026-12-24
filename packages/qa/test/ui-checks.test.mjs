import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  checkA11yContract,
  checkContrast,
  checkMarkupContract,
  checkMotion,
  checkOrphanModules,
  checkTargetSize,
} from "../ui-checks.mjs";

function tree(files) {
  const root = mkdtempSync(join(tmpdir(), "qa-ui-checks-"));
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(join(root, file, ".."), { recursive: true });
    writeFileSync(join(root, file), text);
  }
  return root;
}

// Each helper passes on a fixture it can read, and refuses the same call once an input holds nothing.
function passesThenRefuses(check, options, changes) {
  assert.equal(check(options), 0, "the fixture itself passes");
  for (const change of changes) assert.equal(check({ ...options, ...change }), 1, JSON.stringify(change));
}

test("the accessibility contract refuses inputs that hold nothing", () => {
  const appRoot = tree({
    "src/App.tsx": "export const app = 1;",
    "src/Announcer.tsx": '<div aria-live="polite" />',
    "src/Prompt.tsx": '<div role="alertdialog" aria-live="assertive" />',
    "src/index.css": "button:focus-visible {}",
  });
  passesThenRefuses(checkA11yContract, { appRoot, announcer: "src/Announcer.tsx", blockingPrompts: ["src/Prompt.tsx"] }, [
    { sources: "gone/**/*.tsx" },
    { sources: ["src/**/*.tsx", "gone/**/*.tsx"] },
    { sources: [] },
    { blockingPrompts: [] },
    { blockingPrompts: ["src/Gone.tsx"] },
    { announcer: "src/Gone.tsx" },
    { stylesheet: "src/gone.css" },
  ]);
});

test("the target size and motion checks refuse inputs that hold nothing", () => {
  const block = "*, *::before, *::after { animation-duration: 0s; animation-iteration-count: 1; transition-duration: 0s; scroll-behavior: auto; }";
  const appRoot = tree({ "src/App.tsx": "<div />", "src/index.css": `@media (prefers-reduced-motion: reduce) {\n${block}\n}` });
  const empty = [{ sources: "gone/**/*.tsx" }, { sources: [] }];
  passesThenRefuses(checkTargetSize, { appRoot }, empty);
  passesThenRefuses(checkMotion, { appRoot }, [...empty, { stylesheet: "src/gone.css" }]);
});

test("the contrast check refuses inputs that hold nothing", () => {
  const appRoot = tree({ "theme.css": "@theme {\n  --color-ink: #000000;\n  --color-page: #ffffff;\n}\n", "none.json": "{}" });
  passesThenRefuses(checkContrast, { appRoot, stylesheet: "theme.css", pairs: [["color-ink", "color-page", 4.5, "text"]] }, [
    { pairs: [] },
    { pairs: [["color-ink", "color-gone", 4.5, "text"]] },
    { stylesheet: "gone.css" },
    { palettes: "gone.json" },
    { palettes: "none.json" },
  ]);
});

test("the orphan module check refuses inputs that hold nothing", () => {
  const cwd = tree({ "src/main.ts": 'import "./used";', "src/used.ts": "export const used = 1;" });
  execFileSync("git", ["init", "-q"], { cwd });
  execFileSync("git", ["add", "-A"], { cwd });
  passesThenRefuses(checkOrphanModules, { cwd, entries: ["src/main.ts"] }, [
    { src: "gone" },
    { entries: [] },
    { entries: ["src/main.ts", "src/gone.ts"] },
    { baseline: ["src/gone.ts"] },
  ]);
});

test("the markup contract refuses inputs that hold nothing", () => {
  const appRoot = tree({ "a.tsx": "role" });
  const surface = (checks, file = "a.tsx") => ({ surfaces: [{ file, checks }] });
  const found = { needle: "role", rule: "named", detail: "no role" };
  passesThenRefuses(checkMarkupContract, { appRoot, tag: "markup", passed: "ok", ...surface([found]) }, [
    { surfaces: [] },
    surface([]),
    surface([found], "gone.tsx"),
    surface([{ allOf: [], rule: "empty", detail: "" }]),
    surface([{ rule: "unnamed", detail: "" }]),
  ]);
});

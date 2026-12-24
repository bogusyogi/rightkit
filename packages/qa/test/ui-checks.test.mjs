import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  checkA11yContract,
  checkColourRoles,
  checkContrast,
  checkForbiddenNames,
  checkLockedFiles,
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

test("a locked file passes only with its recorded digest", () => {
  const appRoot = tree({ "icon.bin": "icon" });
  const digest = createHash("sha256").update("icon").digest("hex");
  assert.equal(checkLockedFiles({ appRoot, files: { "icon.bin": digest } }), 0);
  assert.equal(checkLockedFiles({ appRoot, files: { "icon.bin": "0".repeat(64) } }), 1);
  assert.equal(checkLockedFiles({ appRoot, files: { "gone.bin": digest } }), 1);
  assert.equal(checkLockedFiles({ appRoot, files: {} }), 1);
});

test("colour roles hold their values and the reserved token stays in its files", () => {
  const rules = { tokens: "tokens.json", values: { go: "#111111" }, aliases: { accent: "go" }, reserved: "mark-red", allowedFiles: ["src/Mark.tsx"] };
  const tokens = JSON.stringify({ go: "#111111", accent: "#111111" });
  assert.equal(checkColourRoles({ appRoot: tree({ "tokens.json": tokens, "src/Mark.tsx": "mark-red" }), ...rules }), 0);
  assert.equal(checkColourRoles({ appRoot: tree({ "tokens.json": tokens, "src/Other.tsx": "mark-red" }), ...rules }), 1);
  const drifted = JSON.stringify({ go: "#111111", accent: "#222222" });
  assert.equal(checkColourRoles({ appRoot: tree({ "tokens.json": drifted, "src/Mark.tsx": "" }), ...rules }), 1);
  const appRoot = tree({ "tokens.json": tokens, "src/Mark.tsx": "" });
  for (const change of [
    { tokens: "gone.json" },
    { values: {}, aliases: {}, reserved: undefined },
    { aliases: { ghost: "absent" } },
    { allowedFiles: ["src/Gone.tsx"] },
    { sources: "gone/**/*.tsx" },
  ]) assert.equal(checkColourRoles({ appRoot, ...rules, ...change }), 1, JSON.stringify(change));
});

test("a forbidden name is found in names, plist values, images, documents and claims", () => {
  const rules = {
    pattern: /vendorx/i,
    identity: [
      { what: "titles", file: "conf.json", fields: ["app.windows.*.title"] },
      { what: "page title", file: "index.html", capture: /<title>([^<]*)/ },
    ],
    keys: { files: ["*.plist"], names: ["CFBundleName"] },
    images: { files: ["*.svg"], exclude: ["docs/"] },
    documents: ["README.md"],
    claims: { pattern: /beats vendorx/i, sources: ["src/*.ts"] },
  };
  const clean = {
    "conf.json": JSON.stringify({ app: { windows: [{ title: "App" }] } }),
    "index.html": "<title>App</title>",
    "Info.plist": "<key>CFBundleName</key>\n<string>App</string>",
    "logo.svg": "<svg/>",
    "docs/old.svg": "vendorx",
    "README.md": "App",
    "src/a.ts": "const vendorx = 1;",
  };
  const run = (change, override = {}) => {
    const repoRoot = tree({ ...clean, ...change });
    execFileSync("git", ["init", "-q"], { cwd: repoRoot });
    execFileSync("git", ["add", "-A"], { cwd: repoRoot });
    return checkForbiddenNames({ repoRoot, ...rules, ...override });
  };
  assert.equal(run({}), 0);
  for (const change of [
    { "conf.json": JSON.stringify({ app: { windows: [{ title: "VendorX" }] } }) },
    { "index.html": "<title>VendorX</title>" },
    { "Info.plist": "<key>CFBundleName</key>\n<string>VendorX</string>" },
    { "logo.svg": "<svg>vendorx</svg>" },
    { "README.md": "VendorX" },
    { "src/a.ts": "// beats vendorx" },
  ]) assert.equal(run(change), 1, JSON.stringify(change));
  for (const change of [
    { "conf.json": JSON.stringify({ app: { windows: [{}] } }) },
    { "conf.json": JSON.stringify({ app: { windows: [] } }) },
    { "index.html": "<h1>App</h1>" },
    { "Info.plist": "<dict/>" },
  ]) assert.equal(run(change), 1, JSON.stringify(change));
  for (const override of [
    { identity: [{ what: "gone", file: "gone.json", fields: ["name"] }] },
    { identity: [{ what: "unread", file: "conf.json" }] },
    { keys: { files: ["*.yml"], names: ["CFBundleName"] } },
    { keys: { files: ["*.plist", "gone/*.yml"], names: ["CFBundleName"] } },
    { keys: { files: [], names: ["CFBundleName"] } },
    { keys: { files: ["*.plist"], names: [] } },
    { images: { files: ["*.webp"] } },
    { images: { files: [] } },
    { documents: ["GONE.md"] },
    { claims: { pattern: /beats vendorx/i, sources: ["gone/*.ts"] } },
    { claims: { pattern: /beats vendorx/i, sources: [] } },
    { identity: [], keys: undefined, images: undefined, documents: [], claims: undefined },
  ]) assert.equal(run({}, override), 1, JSON.stringify(override));
});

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

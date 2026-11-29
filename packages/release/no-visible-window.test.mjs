import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

// Text scan, not a parser. Every non-test .mjs file under packages/release is read and checked for calls to spawn,
// spawnSync, execFile and execFileSync whose local names come from "node:child_process". A call passes when the
// text of its own argument list (the balanced parentheses after the name) contains `windowsHide: true`. A file that
// imports the same local name from background-process.mjs is treated as using the wrapper and is not checked.
// `shell: true` is flagged anywhere in a checked file.
// What this scan cannot see: a function reference passed without a call (for example `run = spawnSync` as a default
// parameter, unless the wrapper is what gets called); an options object built in a variable before the call; a call
// through a namespace import, a computed name or a re-export; a windowsHide key inside a comment or string; a launch
// by any other route (native addons, COM, a shell started by another tool). Quoted strings are skipped only roughly
// when the parentheses are balanced, so an unbalanced quote or regex literal can shift where the call's text ends.

const here = path.dirname(fileURLToPath(import.meta.url));

// Files exempt from the scan, each with the reason. Keep this list short; a new entry needs an owner's decision.
const ALLOWLIST = [
  { file: "recipe-build.mjs", reason: "resolveLaunch returns a shell launch only for a Windows .cmd shim whose arguments passed SHELL_UNSAFE; the spawner that takes it hides the window" },
  { file: "standalone-clone-verify.mjs", reason: "one pnpm shim call with validated arguments, run through a shell with windowsHide: true in the same options" },
  {
    file: "background-process.mjs",
    reason: "The wrapper module: it imports node:child_process and forces windowsHide: true in its wrappers; spawnSyncInteractive sets windowsHide: false on purpose.",
  },
  {
    file: "spawn-ledger.mjs",
    reason: "Patches node:child_process to record launches; it does not start a process window itself.",
  },
  {
    file: "probe-memo.mjs",
    reason: "Patches node:child_process to memoize or refuse probe launches; it does not start a process window itself.",
  },
  {
    file: "class-a-launch-guard.mjs",
    reason: "Patches node:child_process to refuse Class A launches; it does not start a process window itself.",
  },
  {
    file: "ownership-key-command.mjs",
    reason: "Deliberate visible exception: sets windowsHide: false on purpose.",
  },
  {
    file: "ownership-key-elevation.mjs",
    reason: "Deliberate visible exception: sets windowsHide: false on purpose.",
  },
  {
    file: "ownership-windows-presence.mjs",
    reason: "Deliberate visible exception: sets windowsHide: false on purpose.",
  },
  {
    file: "install-assembled-app.mjs",
    reason: "Deliberate visible exception: launches the installed app, which is meant to show its window.",
  },
];

const CHILD_PROCESS_CALLS = new Set(["spawn", "spawnSync", "execFile", "execFileSync"]);

function listSources(dir, root = dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "node_modules" || entry.name === "fixtures") continue;
      out.push(...listSources(full, root));
    } else if (entry.isFile() && entry.name.endsWith(".mjs") && !entry.name.endsWith(".test.mjs")) {
      out.push(path.relative(root, full).split(path.sep).join("/"));
    }
  }
  return out.sort();
}

// Local names bound to node:child_process launch functions, mapped to the imported name.
function childProcessLocalNames(text) {
  const names = new Map();
  for (const m of text.matchAll(/import\s*\{([^}]*)\}\s*from\s*["']node:child_process["']/g)) {
    for (const part of m[1].split(",")) {
      const t = part.trim();
      if (!t) continue;
      const [imported, local = imported] = t.split(/\s+as\s+/).map((s) => s.trim());
      if (CHILD_PROCESS_CALLS.has(imported)) names.set(local, imported);
    }
  }
  return names;
}

// Local names this file takes from the wrapper module.
function wrapperLocalNames(text) {
  const names = new Set();
  for (const m of text.matchAll(/import\s*\{([^}]*)\}\s*from\s*["'](?:\.\.?\/)*background-process\.mjs["']/g)) {
    for (const part of m[1].split(",")) {
      const t = part.trim();
      if (!t) continue;
      const [, local = t] = t.split(/\s+as\s+/).map((s) => s.trim());
      names.add(local);
    }
  }
  return names;
}

function lineOf(text, index) {
  let line = 1;
  for (let i = 0; i < index; i += 1) if (text.charCodeAt(i) === 10) line += 1;
  return line;
}

// Index of the parenthesis that closes the one at `open`; the text end when unbalanced. Quoted strings are skipped.
function matchParen(text, open) {
  let depth = 0;
  let quote = null;
  for (let i = open; i < text.length; i += 1) {
    const c = text[i];
    if (quote) {
      if (c === "\\") i += 1;
      else if (c === quote) quote = null;
      continue;
    }
    if (c === "'" || c === '"' || c === "`") quote = c;
    else if (c === "(") depth += 1;
    else if (c === ")") {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return text.length - 1;
}

function findViolations(text) {
  const violations = [];
  const local = childProcessLocalNames(text);
  const wrapped = wrapperLocalNames(text);
  for (const alias of local.keys()) {
    if (wrapped.has(alias)) continue;
    const re = new RegExp(`(?<![\\w$.])${alias.replace(/\$/g, "\\$")}\\s*\\(`, "g");
    for (const m of text.matchAll(re)) {
      if (/function\s+$/.test(text.slice(Math.max(0, m.index - 16), m.index))) continue;
      const open = m.index + m[0].length - 1;
      const statement = text.slice(open, matchParen(text, open) + 1);
      if (!/windowsHide\s*:\s*true\b/.test(statement)) {
        violations.push({ line: lineOf(text, m.index), what: `${alias}( without windowsHide: true` });
      }
    }
  }
  for (const m of text.matchAll(/\bshell\s*:\s*true\b/g)) {
    // A mention inside a comment is not a launch.
    const before = text.slice(text.lastIndexOf("\n", m.index) + 1, m.index);
    if (before.includes("//") || before.trimStart().startsWith("*") || before.includes("/*")) continue;
    violations.push({ line: lineOf(text, m.index), what: "shell: true" });
  }
  return violations.sort((a, b) => a.line - b.line);
}

test("every node:child_process launch in packages/release sets windowsHide: true, or is a listed exception", () => {
  const allowed = new Set(ALLOWLIST.map((entry) => entry.file));
  const failures = [];
  for (const rel of listSources(here)) {
    if (allowed.has(rel)) continue;
    const text = fs.readFileSync(path.join(here, rel), "utf8");
    for (const v of findViolations(text)) failures.push(`packages/release/${rel}:${v.line} ${v.what}`);
  }
  assert.equal(failures.length, 0, `visible-window launches (set windowsHide: true, or add a reasoned allowlist entry):\n${failures.join("\n")}`);
});

test("every allowlist entry names a file that exists in packages/release", () => {
  for (const entry of ALLOWLIST) {
    assert.ok(entry.reason && entry.reason.length > 0, `${entry.file} needs a reason`);
    assert.ok(fs.existsSync(path.join(here, entry.file)), `allowlisted file is missing: ${entry.file}`);
  }
});

test("the scanner flags an unhidden call, passes a hidden one, and ignores the wrapper's own imports", () => {
  const bare = `import { spawnSync } from "node:child_process";\nspawnSync("git", args, { cwd });\n`;
  assert.deepEqual(findViolations(bare), [{ line: 2, what: "spawnSync( without windowsHide: true" }]);

  const hidden = `import { spawnSync } from "node:child_process";\nspawnSync("git", args, { cwd, windowsHide: true });\n`;
  assert.deepEqual(findViolations(hidden), []);

  const multiline = `import { spawnSync } from "node:child_process";\nconst r = spawnSync(\n  "git",\n  args,\n  { cwd,\n    windowsHide: true },\n);\n`;
  assert.deepEqual(findViolations(multiline), []);

  const wrapper = `import { spawnSync } from "./background-process.mjs";\nspawnSync("git", args, {});\n`;
  assert.deepEqual(findViolations(wrapper), []);

  const aliased = `import { spawnSync as nodeSpawnSync } from "node:child_process";\nnodeSpawnSync("x", [], {});\n`;
  assert.deepEqual(findViolations(aliased), [{ line: 2, what: "nodeSpawnSync( without windowsHide: true" }]);

  const declaration = `import { spawn } from "node:child_process";\nfunction spawn(a) { return a; }\n`;
  assert.deepEqual(findViolations(declaration), []);

  const shell = `import { execFile } from "node:child_process";\nexecFile("x", [], { windowsHide: true, shell: true });\n`;
  assert.deepEqual(findViolations(shell), [{ line: 2, what: "shell: true" }]);
});

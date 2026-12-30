import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { checkWebLogic } from "../lib/web-logic.mjs";

function repo(t, files, allow = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "web-logic-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "web/src"), { recursive: true });
  for (const [name, text] of Object.entries(files)) writeFileSync(path.join(root, "web/src", name), text);
  writeFileSync(path.join(root, "rightkit-lint.json"), JSON.stringify({ webLogic: { roots: ["web/src"], allow } }));
  return checkWebLogic(root);
}

test("each kind of logic is refused outside the allowlist", (t) => {
  const { findings } = repo(t, {
    "a.ts": 'await crypto.subtle.digest("SHA-256", b);\nawait fetch("/x");\nindexedDB.open("v");\nsessionStorage.getItem("k");\ntype SetupPhase =\n  | "password"\n  | "kit";\nawait navigator.clipboard.writeText("x");\ntype SyncStatus = "idle" | "busy";\nenum FlowState { Idle, Busy }\nconst enum RunStage { Start }\n',
  });
  assert.deepEqual(findings.map((f) => [f.rule, f.line]), [
    ["clipboard", 8],
    ["crypto.subtle", 1],
    ["fetch", 2],
    ["indexedDB", 3],
    ["localStorage", 4],
    ["state-machine", 5],
    ["state-machine", 9],
    ["state-machine", 10],
    ["state-machine", 11],
  ]);
});

test("comments, strings, methods named fetch and tests are not logic", (t) => {
  const { findings } = repo(t, {
    "a.ts": '// fetch(x) and localStorage and navigator.clipboard and enum FlowState\nconst s = "indexedDB https://a.example/fetch() navigator.clipboard enum FlowState";\nconst t = \'type SetupStatus = "a" | "b"\';\nclient.fetch(1);\n/* crypto.subtle */\n',
    "a.test.ts": 'await fetch("/x");\nawait navigator.clipboard.writeText("x");\n',
    "a.d.ts": "declare const s: typeof localStorage;\n",
  });
  assert.deepEqual(findings, []);
});

test("optional chaining on navigator.clipboard is caught and allowlistable", (t) => {
  const denied = repo(t, { "clip.ts": "void navigator?.clipboard?.writeText(x);\n" });
  assert.deepEqual(denied.findings, [{ file: "web/src/clip.ts", line: 1, rule: "clipboard" }]);
  const allowed = repo(t, { "clip.ts": "void navigator?.clipboard?.writeText(x);\n" }, { "web/src/clip.ts": ["clipboard"] });
  assert.deepEqual(allowed, { findings: [], unused: [] });
});

test("an allowance covers only its own use, and a spare one is reported", (t) => {
  const { findings, unused } = repo(t, { "store.ts": 'localStorage.setItem("k", v);\nfetch("/x");\n' }, { "web/src/store.ts": ["localStorage", "indexedDB"] });
  assert.deepEqual(findings.map((f) => f.rule), ["fetch"]);
  assert.deepEqual(unused, [{ file: "web/src/store.ts", rule: "indexedDB" }]);
});

test("inline phase/state unions and indexed-access state aliases are caught", (t) => {
  const { findings } = repo(t, {
    "session.ts": [
      'export interface SessionState {',
      '  readonly phase: "loading" | "locked" | "unlocked";',
      '}',
      'export type SessionPhase = SessionState["phase"];',
      'export type RosterState = RosterVerdict["state"];',
      'type PrfMachine = { stage: "idle" | "begun" };',
      'export interface CleanView { readonly phase: string; readonly state: string; }',
    ].join("\n") + "\n",
  });
  assert.deepEqual(
    findings.map((f) => [f.rule, f.line]),
    [
      ["state-machine", 2],
      ["state-machine", 4],
      ["state-machine", 5],
      ["state-machine", 6],
    ],
  );
});

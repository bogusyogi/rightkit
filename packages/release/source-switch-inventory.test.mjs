// app-check G31 source-switch-inventory: the package's source switch inventory, run in the check on the committed tree.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { RULES, COMPILE_TIER_IDS, UNREADABLE, readJsLiteral, runRules } from "./app-check.mjs";

const rule = RULES.find((r) => r.id === "source-switch-inventory");
const inventory = (switches = []) => JSON.stringify({ schema: 1, app: "demo", switches });

function tree(files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "g31-"));
  for (const [rel, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), text);
  }
  return { root, files: Object.keys(files) };
}
const run = (t, extra = {}) => rule.run({ releaseApps: ["."], ...t, ...extra });

test("G31 is a static rule: it runs in preflight and doctor with every other (GC-A15)", () => {
  assert.ok(rule, "source-switch-inventory is registered");
  assert.equal(rule.gap, "G31");
  assert.equal(COMPILE_TIER_IDS.has("source-switch-inventory"), true);
});

test("an unregistered read is a finding; a registered read and a nonShipped directory are not", () => {
  const t = tree({
    "right-release.config.mjs": "export default {\n  app: 'demo',\n  // releaseSwitches below\n  releaseSwitches: { nonShipped: [ { dir: 'tools', reason: 'never ships' }, ], },\n  targets: { win: { signed: true } },\n};\n",
    "switches.json": inventory([{ name: "DEMO_KNOWN", class: "S6", channel: "env", anchor: "src/main.rs:1", valueType: "enum", note: "x" }]),
    "src/main.rs": "fn main() {\n    let _ = std::env::var(\"DEMO_KNOWN\");\n    let _ = std::env::var(\"DEMO_SECRET_SELECTOR\");\n}\n",
    "tools/helper.rs": "fn helper() { let _ = std::env::var(\"DEMO_TOOL_ONLY\"); }\n",
  });
  const found = run(t);
  assert.equal(found.length, 1, JSON.stringify(found, null, 1));
  assert.match(found[0].problem, /^src\/main\.rs:3: unregistered-read: `DEMO_SECRET_SELECTOR`/);
  assert.equal(found[0].file, "src/main.rs");
  const viaRunner = runRules({ ...t, only: ["source-switch-inventory"], releaseApps: ["."] }).failures;
  assert.equal(viaRunner[0].gap, "G31");
});

test("releaseApps limits the scan to the app the package run builds", () => {
  const t = tree({
    "app/right-release.config.json": JSON.stringify({ app: "app", targets: { mac: {} } }),
    "app/switches.json": inventory(),
    "app/src/lib.rs": "pub fn f() {}\n",
    "e2e/right-release.config.json": JSON.stringify({ app: "e2e", targets: { win: {} } }),
    "e2e/switches.json": inventory(),
    "e2e/src/probe.rs": "pub fn p() { let _ = std::env::var(\"E2E_PROBE\"); }\n",
  });
  assert.equal(run(t, { releaseApps: null }).length, 0, "no app named (a unit run, RightKit's preflight): nothing is scanned");
  assert.equal(run(t, { releaseApps: ["app", "e2e"] }).length, 1);
  assert.equal(run(t, { releaseApps: ["app"] }).length, 0, "the built app is clean");
  const e2e = run(t, { releaseApps: ["e2e"] });
  assert.equal(e2e.length, 1);
  assert.match(e2e[0].problem, /^e2e\/src\/probe\.rs:1: unregistered-read: `E2E_PROBE`/);
});

test("a releaseSwitches the rule cannot read as a literal, an iOS-only app and a missing inventory are skipped", () => {
  const read = "pub fn r() { let _ = std::env::var(\"SKIPPED_READ\"); }\n";
  const computed = tree({ "right-release.config.mjs": "const NON = [{ dir: 'x', reason: 'y' }];\nexport default { releaseSwitches: { nonShipped: NON } };\n", "switches.json": inventory(), "src/a.rs": read });
  assert.deepEqual(run(computed), []);
  const spread = tree({ "right-release.config.mjs": "export default { releaseSwitches: { ...base } };\n", "switches.json": inventory(), "src/a.rs": read });
  assert.deepEqual(run(spread), []);
  const ios = tree({ "right-release.config.json": JSON.stringify({ targets: { ios: {} } }), "switches.json": inventory(), "src/a.rs": read });
  assert.deepEqual(run(ios), []);
  const none = tree({ "right-release.config.json": JSON.stringify({ targets: { win: {} } }), "src/a.rs": read });
  assert.deepEqual(run(none), [], "switches-inventory (G20) reports the missing file");
});

test("a handoff switch with no removal at its clearedAt anchor is a finding (Pulse t6)", () => {
  const t = tree({
    "right-release.config.json": JSON.stringify({ targets: { win: {} } }),
    "switches.json": inventory([{ name: "DEMO_ASKPASS", class: "S7", channel: "env", handoff: { nameConst: "src/a.rs:1", setBy: "src/a.rs:1", clearedAt: "src/a.rs:2" }, note: "nonce" }]),
    "src/a.rs": "pub const ASK: &str = \"DEMO_ASKPASS\";\npub fn read() { let _ = std::env::var(ASK); }\n",
  });
  const found = run(t);
  assert.ok(found.some((f) => /DEMO_ASKPASS/.test(f.problem) && /clearedAt|removes it/.test(f.problem)), JSON.stringify(found, null, 1));
});

test("readJsLiteral reads data and marks code it does not run", () => {
  const text = "x = { a: 'one', \"b\": [1, true, null, `t`], // c\n c: { d: -2.5 }, e: f(), g: `${h}`, ...i, j, };";
  const value = readJsLiteral(text, text.indexOf("{"));
  assert.equal(value.a, "one");
  assert.deepEqual(value.b, [1, true, null, "t"]);
  assert.deepEqual(value.c, { d: -2.5 });
  assert.equal(value.e, UNREADABLE);
  assert.equal(value.g, UNREADABLE);
  assert.equal(value[UNREADABLE], true, "a spread or shorthand entry marks the object");
  assert.equal(readJsLiteral("'a' + b", 0), UNREADABLE);
  assert.equal(readJsLiteral("{ a: 1", 0), UNREADABLE, "an unclosed literal");
});

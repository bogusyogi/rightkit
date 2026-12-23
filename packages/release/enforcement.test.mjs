import assert from "node:assert/strict";
import test from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { scanEnforcement, scanSnapshotEnforcement, parseEnforcementExceptions } from "./enforcement.mjs";
import { sidecarBoundCrate, isDeterministicCompileDiagnostics } from "./deterministic-scans.mjs";
test("EN planted cases fail EN1-EN7", () => {
  const cases = [
    [{ path: "src/x.test.mjs", text: "test()" }, "EN1"],
    [{ path: "src/a.mjs", text: "// EN-EXCEPTION" }, "EN2"],
    [{ path: "src/a.mjs", text: "seed_users()" }, "EN3"],
    [{ path: "src/a.mjs", text: "--remote-debugging-port=9333" }, "EN4"],
    [{ path: "src/a.mjs", text: "PULSE_QA_X=1" }, "EN5"],
    [{ path: "crates/journey/a.mjs", text: "eval(x)" }, "EN6"],
    [{ path: "app-acceptance-lines.mjs", text: "x", appOwned: true }, "EN7"],
  ];
  for (const [f, id] of cases) assert.ok(scanEnforcement([f], { journeyCrates: new Set(["crates/journey"]) }).some((x) => x.id === id), id);
  assert.equal(scanEnforcement([{ path: "src/a.mjs", text: "real data" }]).length, 0);
  // The skill documents Prana ships are not its tests or judge files; code among them, and the same names anywhere else, are judged.
  const shipped = { "membrane/skill-library/qa/evals.json": "a fixture", "membrane/skill-library/architect/acceptance-ledger.md": "x" };
  const judged = { "membrane/skill-library/qa/run.py": "x = Fake()", "hub/evals.json": "a fixture", "docs/acceptance-ledger.md": "x" };
  const scan = (texts) => scanSnapshotEnforcement({ files: Object.keys(texts), readFile: (rel) => texts[rel], appOwned: true, mode: "blocking" }).findings.map((x) => `${x.id} ${x.path}`).sort();
  assert.deepEqual(scan(shipped), []);
  assert.deepEqual(scan(judged), ["EN3 hub/evals.json", "EN3 membrane/skill-library/qa/run.py", "EN7 docs/acceptance-ledger.md"]);
  // Prana, 23 December 2026: a design mockup is not mock data; the names of mock data still are.
  for (const text of ["docs/mockups/Pulse-Mockups", "Visual Mockup Required"]) assert.deepEqual(scanEnforcement([{ path: "src/a.mjs", text }]), [], text);
  for (const text of ["MockUser", "new Mock()", "MockupsterData"]) assert.deepEqual(scanEnforcement([{ path: "src/a.mjs", text }]).map((x) => x.id), ["EN3"], text);
});
const EXC = (...exceptions) => JSON.stringify({ version: 1, exceptions });
const ids = (fails) => fails.map((x) => x.id);

test("EN2: the exception file is parsed; valid entries suppress their rule at their path only", () => {
  const exc = { path: "enforcement-exceptions.json", text: EXC({ rule: "EN3", path: "src/a.mjs", reason: "approved by owner" }) };
  assert.deepEqual(ids(scanEnforcement([{ path: "src/a.mjs", text: "seed_users()" }, exc])), []);
  assert.deepEqual(ids(scanEnforcement([{ path: "src/b.mjs", text: "seed_users()" }, exc])), ["EN3"]);
  const dir = { path: "enforcement-exceptions.json", text: EXC({ rule: "EN5", path: "src/qa/", reason: "owner session" }) };
  assert.deepEqual(ids(scanEnforcement([{ path: "src/qa/x.mjs", text: "PULSE_QA_X=1" }, dir])), []);
  assert.deepEqual(ids(scanEnforcement([{ path: "src/other/x.mjs", text: "PULSE_QA_X=1" }, dir])), ["EN5"]);
});

test("EN2: a malformed or invalid exception file fails EN2 and excepts nothing", () => {
  const f = { path: "src/a.mjs", text: "seed_users()" };
  for (const text of ["{ not json", "[]", JSON.stringify({ version: 2, exceptions: [] }), JSON.stringify({ version: 1 }),
    EXC({ rule: "EN3", path: "src/a.mjs" }), EXC({ rule: "EN3", path: "src/*.mjs", reason: "x" }), EXC({ rule: "EN9", path: "src/a.mjs", reason: "x" })]) {
    const out = scanEnforcement([f, { path: "x/enforcement-exceptions.json", text }]);
    assert.ok(ids(out).includes("EN2"), text);
    assert.ok(ids(out).includes("EN3"), text);
  }
  for (const rule of ["EN2", "EN4", "EN7"]) assert.ok(parseEnforcementExceptions(EXC({ rule, path: "a", reason: "x" })).errors.some((e) => e.includes("cannot be excepted")), rule);
  assert.deepEqual(parseEnforcementExceptions(EXC({ rule: "EN1", path: "a.test.mjs", reason: "x" })).errors, []);
  assert.deepEqual(ids(scanEnforcement([{ path: "src/a.mjs", text: "// EN-EXCEPTION" }])), ["EN2"]);
});

test("EN5: no src/app path narrowing; RIGHTKIT_QA_HIDDEN and RIGHTKIT_QA_MUTE are exempt (ADR-0005 S8)", () => {
  assert.deepEqual(ids(scanEnforcement([{ path: "scripts/run.mjs", text: "process.env.RIGHTKIT_QA_NATIVE" }])), ["EN5"]);
  assert.deepEqual(ids(scanEnforcement([{ path: "crates/x/lib.rs", text: "qa-native" }])), ["EN5"]);
  assert.deepEqual(scanEnforcement([{ path: "scripts/run.mjs", text: "env.RIGHTKIT_QA_HIDDEN = 1; env.RIGHTKIT_QA_MUTE = 1" }]), []);
  assert.deepEqual(ids(scanEnforcement([{ path: "scripts/run.mjs", text: "RIGHTKIT_QA_HIDDEN RIGHTKIT_QA_HIDDEN_X" }])), ["EN5"]);
});

test("EN6: Rust Command::new is not flagged in a journey crate; eval, invoke, .command() and seeds are", () => {
  const jc = { journeyCrates: new Set(["crates/journey"]) };
  const rust = (text) => scanEnforcement([{ path: "crates/journey/src/lib.rs", text }], jc);
  assert.deepEqual(rust("let out = std::process::Command::new(\"git\").arg(\"status\").output()?;\n// run the command and check it"), []);
  for (const bad of ["page.eval(js)", "invoke(\"x\")", "qa.command(\"n\", &args)", "seed_history()", "load fixture"]) assert.ok(ids(rust(bad)).includes("EN6"), bad);
});

test("scanSnapshotEnforcement scans the actual snapshot files, advisory or blocking", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "en-snap-"));
  try {
    const put = (rel, text) => { fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); fs.writeFileSync(path.join(root, rel), text); };
    put("src/clean.mjs", "export const a = 1;");
    put("src/bad.mjs", "seed_users();");
    put("crates/x-e2e/Cargo.toml", "[package]\nname = \"x-e2e\"\nversion = \"0.1.0\"\n");
    put("crates/x-e2e/src/lib.rs", "page.eval(js);");
    put("node_modules/p/index.js", "seed_users();");
    put("docs/GATE-CONTRACT.md", "# doc");
    const adv = scanSnapshotEnforcement({ root });
    assert.equal(adv.mode, "advisory");
    assert.equal(adv.ok, true);
    assert.deepEqual(adv.findings.map((x) => `${x.id} ${x.path}`).sort(), ["EN3 src/bad.mjs", "EN6 crates/x-e2e/src/lib.rs"]);
    assert.ok(adv.lines.includes("EN3 src/bad.mjs: mock/fake/seed data"));
    const blocking = scanSnapshotEnforcement({ root, mode: "blocking" });
    assert.equal(blocking.ok, false);
    const owned = scanSnapshotEnforcement({ root, appOwned: true });
    assert.ok(owned.findings.some((x) => x.id === "EN7" && x.path === "docs/GATE-CONTRACT.md"));
    put("enforcement-exceptions.json", EXC({ rule: "EN3", path: "src/bad.mjs", reason: "owner approved" }, { rule: "EN6", path: "crates/x-e2e/", reason: "owner approved" }));
    const cleared = scanSnapshotEnforcement({ root, mode: "blocking" });
    assert.deepEqual(cleared.findings, []);
    assert.equal(cleared.ok, true);
    const listed = scanSnapshotEnforcement({ root, files: ["src/clean.mjs", "src/gone.mjs"], mode: "blocking" });
    assert.equal(listed.ok, false);
    assert.equal(listed.unreadable.length, 1);
    assert.throws(() => scanSnapshotEnforcement({ root, mode: "strict" }), /mode must be/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("sidecarBoundCrate: frontendDist binds even with no externalBin", () => {
  const read = () => JSON.stringify({ bundle: { frontendDist: "../dist" } });
  assert.equal(sidecarBoundCrate({ dir: "/x", exists: (f) => f.endsWith("tauri.conf.json"), readFile: read }).bound, true);
});
test("step1c: L16 carve-outs, L18 receipt, protocol keying, cap", async () => {
  const { mainOnlyProblem, qaReceiptProblem, compileRowKeyPart, classAConcurrency } = await import("./step1c.mjs");
  assert.equal(mainOnlyProblem({ branch: "main" }), null);
  assert.equal(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/main" } }), null);
  assert.equal(mainOnlyProblem({ branch: "feat", commitArg: "abc", checkoutBranch: "main" }), null);
  assert.match(mainOnlyProblem({ branch: "feat" }), /L16/);
  assert.match(qaReceiptProblem(null), /L18/);
  assert.equal(qaReceiptProblem({ packageSha256: "a".repeat(64), journeyListSha256: "b".repeat(64), session: { id: "s1" } }), null);
  assert.match(qaReceiptProblem({ packageSha256: "a".repeat(64), journeyListSha256: "b".repeat(64), session: {} }), /session record missing or empty/);
  assert.equal(compileRowKeyPart({ brokerProtocolVersion: "3.9", clientBinaryHash: "zzz" }), "broker-protocol:3.9");
  assert.equal(classAConcurrency({ cpus: 16 }), 4);
});
test("proc-macro panic & missing generated inputs are not deterministic", () => {
  assert.equal(isDeterministicCompileDiagnostics("error: proc macro panicked\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error: couldn't read generated/out.rs: No such file or directory\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error: couldn't open out.rs: The system cannot find the file specified.\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error: couldn't open out.rs: The system cannot find the path specified.\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error: could not read gen.rs (os error 2)\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error: could not read gen.rs (os error 3)\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error[E0308]: mismatched types\ncould not compile `x`"), true);
});

// ---- precision: each false-positive class must not fire, each real pattern must still fire ----------------------
const scan1 = (file, text, opts) => ids(scanEnforcement([{ path: file, text }], opts));

test("EN1 precision: reads the path, and test attributes only in Rust code", () => {
  assert.deepEqual(scan1("docs/inv.json", '{"path": "core/tests/activity.rs"}'), []);
  assert.deepEqual(scan1("journeys.toml", 'sources = ["hub/qa-e2e/tests/hub_sections.rs"]'), []);
  assert.deepEqual(scan1("qa/a.scenario.toml", "# hub_tour() in hub/qa-e2e/tests/ui.rs"), []);
  assert.deepEqual(scan1("scripts/comments.mjs", "if (r.test.test(group.text)) {}"), []);
  assert.deepEqual(scan1("src/lib.rs", "// #[test] is how tests are marked\nfn a() {}"), []);
  assert.deepEqual(scan1("src/x.test.mjs", "test()"), ["EN1"]);
  assert.deepEqual(scan1("core/tests/activity.rs", "fn a() {}"), ["EN1"]);
  assert.deepEqual(scan1("tests/a.rs", "fn a() {}"), ["EN1"]);
  assert.deepEqual(scan1("src/lib.rs", "#[test]\nfn a() {}"), ["EN1"]);
  assert.deepEqual(scan1("src/lib.rs", "#[cfg(test)]\nmod t {}"), ["EN1"]);
});

test("EN3 precision: seed_ names, negations, comments, schema literal, docs inventories, toml captions", () => {
  const clean = [["a.rs", "fn seed_attempts() {}"], ["a.rs", "seed_ids: &[String]"], ["a.rs", "seed_32: *const u8"], ["a.rs", "pub seed_documents: Vec<String>"],
    ["Cargo.toml", 'description = "real data; no fixture, mock or redirected folder."'], ["a.toml", "# (real scan, no fixture) minus its fixtures"],
    ["a.rs", "// no mock_data here\nfn a() {}"], [".rightkit/secret-scan-records.json", '{"records":[{"kind": "fixture", "path": "src/a.rs"}]}'],
    ["docs/test-inventory.json", '{"name": "fixture: ${name}"}'], ["qa/j.scenario.toml", 'label = "holds the QA fixture notepad.exe"']];
  for (const [file, text] of clean) assert.deepEqual(scan1(file, text), [], file + " " + text);
  const real = [["a.rs", "seed_users()"], ["a.rs", "seed_data(1)"], ["a.mjs", "const m = new MockServer()"], ["a.mjs", "mock_db()"], ["a.mjs", "fake_users"],
    ["a.mjs", "const x = dummy_data"], ["a.toml", 'path = "fixtures/a.json"'], ["a.mjs", "// seeded\nconst a = fixture;"], ["src/data.json", '{"kind": "fixture"}'],
    [".rightkit/secret-scan-records.json", '{"x": "fixture"}'], ["docs/a.rs", "seed_users()"], ["a.toml", 'name = "fixture"'], ["a.toml", 'label = "x"\nmock_path = 1']];
  for (const [file, text] of real) assert.deepEqual(scan1(file, text), ["EN3"], file + " " + text);
});

test("EN3 precision: the fake-data linter may spell its ban list and nothing else", () => {
  const ban = "const BANNED_WORDS = new Set(['mock', 'fixture']);\nconst BANNED_DIRS = /^(fixtures?|mocks?)$/i;\nif (/^(fixtures?|mocks?|fakes?|stubs?)\\./i.test(name)) {}";
  assert.deepEqual(scan1("scripts/lint/no-fake-data.mjs", ban), []);
  assert.deepEqual(scan1("scripts/lint/no-fake-data.mjs", ban + "\nconst m = new MockServer();"), ["EN3"]);
  assert.deepEqual(scan1("scripts/other.mjs", ban), ["EN3"]);
});

test("EN5 precision: comments and _comment fields are not switches; code is", () => {
  assert.deepEqual(scan1("engine/Cargo.toml", "# no link, remote or test-mode unless on\n[dependencies]"), []);
  assert.deepEqual(scan1("rightkit-qa.toml", "# RIGHTKIT_QA_UI_BINARY or [ui].binaries also work.\n[ui]"), []);
  assert.deepEqual(scan1("ci/gate.config.json", JSON.stringify({ _comment: "Membrane's qa-native is gone", rust: {} })), []);
  assert.deepEqual(scan1("a.rs", "// qa-native was deleted\nfn a() {}\n/* PULSE_QA_X */"), []);
  assert.deepEqual(scan1("a.rs", 'let url = "http://x"; let k = "PULSE_QA_X";'), ["EN5"]);
  assert.deepEqual(scan1("Cargo.toml", 'x = 1 # fine\nfeatures = ["test-mode"]'), ["EN5"]);
  assert.deepEqual(scan1(".rightkit-test-env.json", '["PULSE_QA_SHOTS"]'), ["EN5"]);
  assert.deepEqual(scan1("ci/gate.config.json", JSON.stringify({ _comment: "x", env: "RIGHTKIT_QA_NATIVE" })), ["EN5"]);
});

test("journey crates: journeys.toml [[adapter]] manifests are journey crates, so their #[test] is not EN1", () => {
  const files = ["journeys.toml", "hub/qa-e2e/Cargo.toml", "hub/qa-e2e/tests/hub_sections.rs", "src/lib.rs"];
  const content = {
    "journeys.toml": '[[adapter]]\nname = "x"\nbuild = ["cargo", "test", "--manifest-path", "hub/qa-e2e/Cargo.toml", "--test", "hub_sections"]\n[[bridge]]\napp = "x"\n',
    "hub/qa-e2e/Cargo.toml": '[package]\nname = "pulse-hub-qa"\ndescription = "no fixture, mock or redirected folder."\n',
    "hub/qa-e2e/tests/hub_sections.rs": "#[test]\nfn opens() {}",
    "src/lib.rs": "#[test]\nfn unit() {}",
  };
  const r = scanSnapshotEnforcement({ files, mode: "blocking", readFile: (f) => content[f] });
  assert.deepEqual(r.findings.map((x) => x.id + " " + x.path), ["EN1 src/lib.rs"]);
  const bad = { ...content, "hub/qa-e2e/tests/hub_sections.rs": "page.eval(js);" };
  assert.ok(scanSnapshotEnforcement({ files, mode: "blocking", readFile: (f) => bad[f] }).findings.some((x) => x.id === "EN6"));
  assert.ok(scan1("crates/journey/a.toml", "load a fixture", { journeyCrates: new Set(["crates/journey"]) }).includes("EN6"));
});

// ---- round 2 precision ---------------------------------------------------------------------------------------
test("EN1 round 2: globs and path prose are not tests; test code in a tests/ directory is", () => {
  assert.deepEqual(scan1("biome.json", '{"files": {"includes": ["!**/tests/visual-baselines"]}}'), []);
  assert.deepEqual(scan1("right-release.config.mjs", 'export const releaseBuildExcludes = ["**/tests/**", "**/*.test.*"];'), []);
  assert.deepEqual(scan1("scripts/a.py", 'ROOT = "D:/Claude/app/tests/asr_global_eval"'), []);
  assert.deepEqual(scan1("app/tests/scenarios/launch.scenario.toml", "[[step]]\nact = 'open'"), []);
  assert.deepEqual(scan1("app/tests/test_a.py", "def test_a(): pass"), ["EN1"]);
  assert.deepEqual(scan1("app/tests/a.mjs", "x"), ["EN1"]);
});

test("EN5 round 2: history prose, docs records, journey-runner env, docstrings; real switches still fire", () => {
  assert.deepEqual(scan1(".rightkit/advisory-exceptions.json", JSON.stringify({ reason: "glib removed 2026-11-01 (dropped from qa-native: the runner drives it)" })), []);
  assert.deepEqual(scan1("journeys.toml", "# RIGHTKIT_QA_TIER=all selects the tier\n[a]"), []);
  assert.deepEqual(scan1("docs/rightkit-inventory/files.json", '{"path": "scripts/qa-native-env.mjs"}'), []);
  assert.deepEqual(scan1("dogfood/e2e.py", '"""Replaces the suite that needed a `test-mode` build."""\nx = 1'), []);
  const jc = { journeyCrates: new Set(["app/qa-e2e/"]) };
  assert.deepEqual(scan1("app/qa-e2e/src/lib.rs", 'let b = env::var_os("RIGHTKIT_QA_ENGINE");', jc), []);
  assert.deepEqual(scan1("app/src/lib.rs", 'let b = env::var_os("RIGHTKIT_QA_ENGINE");', jc), ["EN5"]);
  assert.deepEqual(scan1("app/qa-e2e/src/lib.rs", 'let b = env::var_os("PULSE_QA_SHOTS");', jc), ["EN5"]);
  assert.deepEqual(scan1("dogfood/e2e.py", 'x = """data"""\nprint("test-mode")'), ["EN5"]);
  assert.deepEqual(scan1("rightkit-mandatory.json", JSON.stringify({ n: "src-tauri feature qa-native" })), ["EN5"]);
  assert.deepEqual(scan1("docs/a.rs", 'let k = "PULSE_QA_X";'), ["EN5"]);
  const guard = "const forbidden = [\n  /test-mode/,\n  /qa-native/,\n];\nconst devBuildForbidden = /--debug|test-mode/;\nfail(\"uses test-mode\");\n";
  assert.deepEqual(scan1("scripts/check-release-refuses-qa.mjs", guard), []);
  assert.deepEqual(scan1("scripts/check-release-refuses-qa.mjs", guard + "process.env.PULSE_QA_X = 1;\nconst m = 'test-mode';"), ["EN5"]);
  assert.deepEqual(scan1("scripts/other.mjs", guard), ["EN5"]);
});

test("EN3 round 2: docs yaml prose is not data", () => {
  assert.deepEqual(scan1("docs/pending/tasks.yaml", 'tests: ["canonical hash golden fixtures"]'), []);
  assert.deepEqual(scan1("src/tasks.yaml", 'tests: ["golden fixtures"]'), ["EN3"]);
  assert.deepEqual(scan1("src/a.py", 'x = {"seed_sha256": 1, "seed_ids": []}'), []);
});

test("EN7 round 2: judge-receipts is a model-grading record, real judge files still fire", () => {
  const en7 = (file) => ids(scanEnforcement([{ path: file, text: "x", appOwned: true }]));
  assert.deepEqual(en7("bakeoff/x/judge-receipts.jsonl"), []);
  assert.deepEqual(en7("judge.mjs"), ["EN7"]);
  assert.deepEqual(en7("tools/judge-config.json"), ["EN7"]);
  assert.deepEqual(en7("app-acceptance-lines.mjs"), ["EN7"]);
  assert.deepEqual(en7("docs/GATE-CONTRACT.md"), ["EN7"]);
});

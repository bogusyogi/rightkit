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

test("EN5: the owner-session names are exempt only inside the crates that own them (ADR-0005 S8)", () => {
  const own = { ownerSessionCrates: new Set(["crates/rightkit-control/"]) };
  const names = 'const A: &str = "RIGHTKIT_QA_CONTROL_TOKEN_FILE"; RIGHTKIT_QA_HIDDEN RIGHTKIT_QA_MUTE RIGHTKIT_QA_WINDOW_LABEL';
  assert.deepEqual(scanEnforcement([{ path: "crates/rightkit-control/src/service/session.rs", text: names }], own), []);
  assert.deepEqual(ids(scanEnforcement([{ path: "src-tauri/src/main.rs", text: names }], own)), ["EN5"]);
  assert.deepEqual(ids(scanEnforcement([{ path: "scripts/run.mjs", text: "env.RIGHTKIT_QA_HIDDEN = 1; env.RIGHTKIT_QA_MUTE = 1" }])), ["EN5"]);
  assert.deepEqual(ids(scanEnforcement([{ path: "scripts/run.mjs", text: "process.env.RIGHTKIT_QA_NATIVE" }])), ["EN5"]);
  assert.deepEqual(ids(scanEnforcement([{ path: "crates/x/lib.rs", text: "qa-native" }])), ["EN5"]);
  assert.deepEqual(ids(scanEnforcement([{ path: "crates/rightkit-control/src/a.rs", text: "RIGHTKIT_QA_HIDDEN RIGHTKIT_QA_HIDDEN_X" }], own)), ["EN5"]);
  assert.deepEqual(ids(scanEnforcement([{ path: "crates/rightkit-control/src/a.rs", text: "RIGHTKIT_QA_NATIVE" }], own)), ["EN5"]);
});

test("EN5: a crate an app names rightkit-control is not exempt; the RightKit repository's own crate is", () => {
  const tree = {
    "crates/rightkit-control/Cargo.toml": '[package]\nname = "rightkit-control"\n',
    "crates/rightkit-control/src/session.rs": 'const A: &str = "RIGHTKIT_QA_HIDDEN";',
    "crates/rightkit-qa/Cargo.toml": '[package]\nname = "rightkit-qa"\n',
    "crates/rightkit-qa/src/launch.rs": 'const A: &str = "RIGHTKIT_QA_MUTE";',
    "src-tauri/src/main.rs": 'const A: &str = "RIGHTKIT_QA_HIDDEN";',
  };
  const files = Object.keys(tree);
  const run = (appOwned) => scanSnapshotEnforcement({ files, readFile: (rel) => tree[rel], mode: "blocking", appOwned });
  assert.deepEqual(run(false).findings.map((f) => f.path), ["src-tauri/src/main.rs"]);
  assert.deepEqual(run(true).findings.map((f) => f.path).sort(), ["crates/rightkit-control/src/session.rs", "crates/rightkit-qa/src/launch.rs", "src-tauri/src/main.rs"]);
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

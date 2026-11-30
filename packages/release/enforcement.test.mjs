import assert from "node:assert/strict";
import test from "node:test";
import { scanEnforcement } from "./enforcement.mjs";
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
  assert.equal(qaReceiptProblem({ packageSha256: "a".repeat(64), journeyListSha256: "b".repeat(64), session: {} }), null);
  assert.equal(compileRowKeyPart({ brokerProtocolVersion: "3.9", clientBinaryHash: "zzz" }), "broker-protocol:3.9");
  assert.equal(classAConcurrency({ cpus: 16 }), 4);
});
test("proc-macro panic & missing generated inputs are not deterministic", () => {
  assert.equal(isDeterministicCompileDiagnostics("error: proc macro panicked\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error: couldn't read generated/out.rs: No such file or directory\ncould not compile `x`"), false);
  assert.equal(isDeterministicCompileDiagnostics("error[E0308]: mismatched types\ncould not compile `x`"), true);
});

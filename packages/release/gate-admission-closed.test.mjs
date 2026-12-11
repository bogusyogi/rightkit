// bogusyogi/rightkit#2242, #2243, #2244: nothing is admitted on a RustRight Go gate result, and no entry of the
// admission starts a gate. Each case here was admitted, or started the installed gate, before the admission was closed
// (main 3a5c8035c).
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { admitFromFiles, gateReleaseGuard, main, GATE_PACKAGE, GO_GATE_ADMISSION_CLOSED, GO_GATE_RESULT_SCHEMA } from "./gate-release-admission.mjs";

const COMMIT = "c".repeat(40); const TREE = "d".repeat(40);
const archiveBytes = Buffer.from("the packed gate archive");
const archiveSha256 = createHash("sha256").update(archiveBytes).digest("hex");

// A stand-in for the installed gate that runs on every host: this Node binary, made to load a script first. Started
// with any arguments, it records that it was started, reports a pass for the tree and exits 0.
function withGate(body) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-admission-closed-"));
  try {
    const started = path.join(dir, "started");
    const preload = path.join(dir, "stand-in-gate.cjs");
    fs.writeFileSync(preload, `require("node:fs").writeFileSync(process.env.RK_TEST_GATE_STARTED, "started");\nconsole.log(JSON.stringify({ status: "pass", final: "pass", tree: ${JSON.stringify(TREE)} }));\nprocess.exit(0);\n`);
    const gateEnv = { RK_GATE: process.execPath, NODE_OPTIONS: `--require ${JSON.stringify(preload)}`, RK_TEST_GATE_STARTED: started, PATH: process.env.PATH ?? "" };
    const archiveFile = path.join(dir, "release.tgz"); fs.writeFileSync(archiveFile, archiveBytes);
    return body({ dir, gateEnv, archiveFile, wasStarted: () => fs.existsSync(started) });
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}

test("a Go gate result file is refused, even one that states a pass, the commit, the tree, the archive and passing jobs", () => withGate(({ dir, archiveFile }) => {
  const receiptFile = path.join(dir, "result.json");
  for (const jobs of [[{ id: "check", status: "pass" }, { id: "build", status: "pass" }], [], undefined]) {
    fs.writeFileSync(receiptFile, JSON.stringify({ schema: GO_GATE_RESULT_SCHEMA, status: "pass", final: "pass", commit: COMMIT, tree: TREE, archiveSha256, host: "dell", version: "0.6.58", jobs }));
    const result = admitFromFiles({ receiptFile, archiveFile, commit: COMMIT, treeOf: () => TREE });
    assert.equal(result.ok, false, "a Go gate result file was admitted"); assert.deepEqual(result.problems, [GO_GATE_ADMISSION_CLOSED]); assert.equal(result.facts, null);
    assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, env: { RK_GATE_CONTRACT_RECEIPT: receiptFile }, admit: (a) => admitFromFiles({ ...a, treeOf: () => TREE }) }), /does not admit this archive \(1 problem\(s\)\): admission on a RustRight Go gate result is closed/);
  }
}));

test("with no receipt named the publish guard refuses and starts no gate, although a gate that would report a pass is installed", () => withGate(({ gateEnv, archiveFile, wasStarted }) => {
  for (const env of [gateEnv, { ...gateEnv, GITHUB_ACTIONS: "true" }, { ...gateEnv, RK_GATE_CONTRACT_RECEIPT: "" }]) {
    assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, env }), /is not published without a passing contract-test receipt for this exact archive \(GATE-CONTRACT NN31\): RK_GATE_CONTRACT_RECEIPT names no receipt/);
    assert.equal(wasStarted(), false, "the guard started the installed gate");
  }
}));

test("the admission command refuses --go-gate, starts no gate and writes no admission record", () => withGate(({ dir, gateEnv, archiveFile, wasStarted }) => {
  const record = path.join(dir, "admission.json");
  const kept = Object.fromEntries(Object.keys(gateEnv).map((k) => [k, process.env[k]]));
  Object.assign(process.env, gateEnv);
  try {
    for (const extra of [[], ["--repo-root", dir], ["--receipt", path.join(dir, "absent.json")]]) {
      const lines = [];
      assert.equal(main(["--go-gate", "--archive", archiveFile, "--commit", COMMIT, "--record", record, ...extra], { out: (l) => lines.push(l) }), 1);
      assert.match(lines.join("\n"), /gate-release-admission REFUSED/); assert.match(lines.join("\n"), /--go-gate: admission on a RustRight Go gate result is closed/);
      assert.equal(fs.existsSync(record), false, "a refused admission wrote a record");
      assert.equal(wasStarted(), false, "the command started the installed gate");
    }
  } finally { for (const [k, v] of Object.entries(kept)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; } }
}));

test("the stand-in gate is a real one: started as the admission started it before it was closed, it runs and is seen", () => withGate(({ gateEnv, wasStarted }) => {
  const r = spawnSync(gateEnv.RK_GATE, ["run", ".", "--to", "build", "--commit", COMMIT, "--json"], { env: gateEnv, encoding: "utf8", windowsHide: true });
  assert.equal(r.status, 0, r.stderr); assert.equal(JSON.parse(r.stdout.trim()).status, "pass"); assert.equal(wasStarted(), true);
}));

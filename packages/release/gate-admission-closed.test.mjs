// bogusyogi/rightkit#2242, #2243, #2244: admission on a RustRight Go gate result is closed. Each case here was admitted,
// or started the installed gate, before it was closed.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { admitFromFiles, gateReleaseGuard, main, GATE_PACKAGE, GO_GATE_ADMISSION_CLOSED, GO_GATE_RESULT_SCHEMA } from "./gate-release-admission.mjs";

const COMMIT = "c".repeat(40); const TREE = "d".repeat(40);
const archiveBytes = Buffer.from("the packed gate archive");
const archiveSha256 = createHash("sha256").update(archiveBytes).digest("hex");

// A stand-in for the installed gate: it records that it was started and reports a pass for any commit.
function withGate(body) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-admission-closed-"));
  try {
    const started = path.join(dir, "started");
    const gate = path.join(dir, process.platform === "win32" ? "gate.cmd" : "gate");
    fs.writeFileSync(gate, process.platform === "win32"
      ? `@echo off\r\necho started> "${started}"\r\necho {"status":"pass","tree":"${TREE}"}\r\n`
      : `#!/bin/sh\necho started > '${started}'\necho '{"status":"pass","tree":"${TREE}"}'\n`, { mode: 0o755 });
    const archiveFile = path.join(dir, "release.tgz"); fs.writeFileSync(archiveFile, archiveBytes);
    return body({ dir, gate, archiveFile, wasStarted: () => fs.existsSync(started) });
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}

test("a Go gate result file is refused, even one that states a pass, the commit, the tree, the archive and passing jobs", () => withGate(({ dir, archiveFile }) => {
  const receiptFile = path.join(dir, "result.json");
  for (const jobs of [[{ id: "check", status: "pass" }, { id: "build", status: "pass" }], [], undefined]) {
    fs.writeFileSync(receiptFile, JSON.stringify({ schema: GO_GATE_RESULT_SCHEMA, status: "pass", commit: COMMIT, tree: TREE, archiveSha256, host: "dell", version: "0.6.58", jobs }));
    const result = admitFromFiles({ receiptFile, archiveFile, commit: COMMIT, treeOf: () => TREE });
    assert.equal(result.ok, false); assert.deepEqual(result.problems, [GO_GATE_ADMISSION_CLOSED]); assert.equal(result.facts, null);
    assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, env: { RK_GATE_CONTRACT_RECEIPT: receiptFile } }), /does not admit this archive \(1 problem\(s\)\): admission on a RustRight Go gate result is closed/);
  }
}));

test("with no receipt named the publish guard refuses and starts no gate, although a gate that would report a pass is installed", () => withGate(({ dir, gate, archiveFile, wasStarted }) => {
  for (const env of [{ RK_GATE: gate, PATH: dir }, { PATH: dir }, { RK_GATE: gate, PATH: dir, GITHUB_ACTIONS: "true" }, { RK_GATE: gate, PATH: dir, RK_GATE_CONTRACT_RECEIPT: "" }]) {
    assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, env }), /is not published without a passing contract-test receipt for this exact archive \(GATE-CONTRACT NN31\): RK_GATE_CONTRACT_RECEIPT names no receipt/);
    assert.equal(wasStarted(), false, "the guard started the installed gate");
  }
}));

test("the admission command refuses --go-gate, starts no gate and writes no admission record", () => withGate(({ dir, gate, archiveFile, wasStarted }) => {
  const record = path.join(dir, "admission.json");
  const kept = { RK_GATE: process.env.RK_GATE, PATH: process.env.PATH };
  process.env.RK_GATE = gate; process.env.PATH = `${dir}${path.delimiter}${kept.PATH ?? ""}`;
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

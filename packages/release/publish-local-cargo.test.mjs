import assert from "node:assert/strict";
import test from "node:test";
import { gateBuildProblems, parseArgs, publishLocalCargo } from "./publish-local-cargo.mjs";

const commit = "85b00c293a3165f241f6bb59e19f3de66ee35183";
const tree = "1e60f055878b8c0d775e97e602e1f7b7df7b6aba";
const name = "rightkit-dictation-command-host";
const passing = (over = {}) => ({ ok: true, problems: [], workspaces: [name], digests: { build_digest: "c".repeat(64), test_digest: "0".repeat(64), tests_status: "pass" }, reply: { commit, tree, to: "build", class_a: "pass" }, ...over });

test("a passing gate build of the named crate on the commit's tree admits it", () => {
  assert.deepEqual(gateBuildProblems(passing(), { name, commit, tree }), []);
});

test("a failing gate build, another tree, or another workspace is refused", () => {
  assert.match(gateBuildProblems(passing({ ok: false, problems: ["Class A for x is \"fail\", not \"pass\""] }), { name, commit, tree }).join(), /Class A/);
  assert.match(gateBuildProblems(passing({ ok: false, problems: [] }), { name, commit, tree }).join(), /did not pass/);
  assert.match(gateBuildProblems(passing({ reply: { commit, tree: "f".repeat(40) } }), { name, commit, tree }).join(), /tree/);
  assert.match(gateBuildProblems(passing({ workspaces: ["rightkit-llm"] }), { name, commit, tree }).join(), /lists no workspace rightkit-dictation-command-host/);
});

test("on Windows the commit is unpacked with the system's own tar, and its message is in the refusal", async () => {
  const called = [];
  const run = (cmd, args) => {
    if (cmd !== "git") { called.push(cmd); return { status: 2, stderr: "tar: broken archive\n" }; }
    if (args[0] === "rev-parse") return { status: 0, stdout: args[1].endsWith("^{tree}") ? tree : commit };
    if (args[0] === "show") return { status: 0, stdout: `[package]\nname = "${name}"\nversion = "0.3.8"\n` };
    return { status: 0, stdout: "" };
  };
  const options = { run, fetchImpl: async () => ({ status: 404, ok: false }), readStored: () => passing(), log: () => {}, platform: "win32", env: { SystemRoot: "C:\\Windows", Path: "C:\\Program Files\\Git\\usr\\bin" } };
  await assert.rejects(publishLocalCargo(["--crate", name, "--commit", commit], options), /unpacking the commit failed \(C:\\Windows\\System32\\tar\.exe\): tar: broken archive/);
  assert.deepEqual(called, ["C:\\Windows\\System32\\tar.exe"]);
});

test("the retired --compile-report option is refused; --crate and --commit are required", () => {
  assert.throws(() => parseArgs(["--crate", name, "--commit", commit, "--compile-report", "r.json"]), /unknown option --compile-report/);
  assert.throws(() => parseArgs(["--commit", commit]), /--crate/);
  assert.throws(() => parseArgs(["--crate", name]), /--commit/);
  assert.equal(parseArgs(["--crate", name, "--commit", commit]).crate, name);
});

test("publish asks the gate for the named crate's build at the commit and stops before packaging when it has none", async () => {
  const asked = [];
  const run = (cmd, args) => {
    if (cmd !== "git") throw new Error(`unexpected ${cmd}`);
    if (args[0] === "rev-parse" && args[1].endsWith("^{tree}")) return { status: 0, stdout: tree };
    if (args[0] === "rev-parse") return { status: 0, stdout: commit };
    if (args[0] === "show") return { status: 0, stdout: `[package]\nname = "${name}"\nversion = "0.3.8"\n` };
    return { status: 0, stdout: "" };
  };
  const fetchImpl = async () => ({ status: 404, ok: false });
  const readStored = (q) => { asked.push(q); return passing({ ok: false, problems: ["`gate stored` exited 1"] }); };
  await assert.rejects(publishLocalCargo(["--crate", name, "--commit", commit], { run, fetchImpl, readStored, log: () => {} }), /gate holds no passing build of rightkit-dictation-command-host 0\.3\.8.*gate build \. --commit/);
  assert.deepEqual(asked.map((q) => [q.commit, q.to, q.workspace, q.requireOutputs]), [[commit, "build", name, false]]);
});

test("the whole commit is unpacked and the archive is built before upload, unless the crate's platforms leave this host out", async () => {
  const packedOn = async (platform, rust) => {
    const cargo = []; const archives = [];
    const run = (cmd, args) => {
      if (cmd === "cargo") { cargo.push(args); return { status: 1, stderr: "stopped here" }; }
      if (cmd !== "git") return { status: 0, stdout: "" };
      if (args[0] === "archive") archives.push(args);
      if (args[0] === "rev-parse") return { status: 0, stdout: args.at(-1).endsWith("^{tree}") ? tree : commit };
      if (args[0] === "show") return { status: 0, stdout: args[1].endsWith("ci/gate.config.json") ? JSON.stringify({ rust }) : `[package]\nname = "${name}"\nversion = "0.3.8"\n` };
      return { status: 0, stdout: "" };
    };
    await assert.rejects(publishLocalCargo(["--crate", name, "--commit", commit], { run, fetchImpl: async () => ({ status: 404, ok: false }), readStored: () => passing(), log: () => {}, platform }), /cargo package failed: stopped here/);
    assert.deepEqual(archives, [["archive", "--format=tar", commit]]);
    assert.equal(cargo.length, 1);
    return cargo[0];
  };
  assert.deepEqual((await packedOn("darwin", {})).slice(0, 4), ["package", "--locked", "-p", name]);
  const elsewhere = { [name]: { platforms: ["win32"], platformsReason: "Windows only" } };
  assert.deepEqual((await packedOn("darwin", elsewhere)).slice(0, 5), ["package", "--locked", "--no-verify", "-p", name]);
});

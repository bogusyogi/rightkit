import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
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
  await assert.rejects(publishLocalCargo(["--crate", name, "--commit", commit], options), /crate folder failed \(C:\\Windows\\System32\\tar\.exe\): tar: broken archive/);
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

test("the crate is packaged inside its workspace: root manifest, lockfile and vendored patches are unpacked with it", async () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-publish-local-test-"));
  try {
    const write = (file, text) => { fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true }); fs.writeFileSync(path.join(repo, file), text); };
    write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    write("Cargo.lock", "version = 4\n");
    write("vendor/patched/Cargo.toml", "[package]\n");
    write(`crates/${name}/Cargo.toml`, `[package]\nname = "${name}"\nversion = "0.3.8"\n`);
    const git = (args, options = {}) => spawnSync("git", args, { ...options, cwd: repo, windowsHide: true });
    git(["init", "-q"]); git(["add", "-A"]);
    assert.equal(git(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-qm", "one"]).status, 0);
    let found = null;
    const run = (cmd, args, options) => {
      if (cmd === "git") return ["fetch", "merge-base"].includes(args[0]) ? { status: 0, stdout: "" } : git(args, options);
      if (cmd !== "cargo") return spawnSync(cmd, args, { ...options, windowsHide: true });
      const root = path.resolve(path.dirname(args[args.indexOf("--manifest-path") + 1]), "..", "..");
      found = ["Cargo.toml", "Cargo.lock", "vendor/patched/Cargo.toml"].filter((file) => fs.existsSync(path.join(root, file)));
      return { status: 1, stderr: "stop here" };
    };
    const head = String(git(["rev-parse", "HEAD"]).stdout).trim();
    const readStored = () => passing({ reply: { commit: head, tree: String(git(["rev-parse", "HEAD^{tree}"]).stdout).trim() } });
    await assert.rejects(publishLocalCargo(["--crate", name, "--commit", head], { run, fetchImpl: async () => ({ status: 404, ok: false }), readStored, log: () => {} }), /cargo package failed: stop here/);
    assert.deepEqual(found, ["Cargo.toml", "Cargo.lock", "vendor/patched/Cargo.toml"]);
  } finally {
    fs.rmSync(repo, { recursive: true, force: true });
  }
});

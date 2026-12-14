// SSOT L186, L188, L200, L204. The only build entry is the CLI in the actual
// package. This small app has no registry dependencies. The changed lock
// belongs to a member, and the failing test changes no compiler input.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const hash = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const workspace = "native";
const flags = "--workspace --locked --offline --release";
const reads = ["Cargo.toml", "Cargo.lock", "member", "src", "rust-toolchain.toml"];
const plan = {
  checks: [
    { id: "standard", standard: true },
    { id: "lock-native", dir: ".", cmd: "cargo metadata --locked --offline --format-version 1",
      reads: ["Cargo.toml", "member", "Cargo.lock", "rust-toolchain.toml"] },
  ],
  workspaces: [{
    id: workspace, dir: ".", reads,
    b: ["cargo clippy " + flags + " --all-targets -- -D warnings", "cargo test " + flags + " --bins --no-run"],
    build: [{ cmd: "cargo build " + flags, outputs: ["release/rk_native{exe}"] }],
    tests: [{ cmd: "cargo test " + flags + " --bins --no-fail-fast -- --nocapture", reads: ["mode.txt"] }],
  }],
};

export async function nativeJourney({ pkg, env, run, engine }) {
  const shipped = (name) => import(pathToFileURL(path.join(pkg, name)));
  const { doorRefusal } = await shipped("door.mjs");
  const { readGateStored } = await shipped("gate-release-admission.mjs");
  const release = path.join(pkg, JSON.parse(fs.readFileSync(path.join(pkg, "package.json"))).bin["right-release"]);
  const repo = fs.mkdtempSync(path.join(env.RUNNER_TEMP, "native-"));
  const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true });
    fs.writeFileSync(path.join(repo, file), text);
  };
  const commit = (message) => {
    git("add", ".");
    git("-c", "user.name=Gate acceptance", "-c", "user.email=gate@example.invalid", "commit", "-qm", message);
    return git("rev-parse", "HEAD");
  };
  const member = '[package]\nname = "value"\nversion = "0.1.0"\nedition = "2021"\n';
  const jobsDir = path.join(env.GATE_HOME, "jobs");
  const jobs = () => fs.existsSync(jobsDir) ? fs.readdirSync(jobsDir).sort() : [];
  const result = (before, sha) => {
    const created = jobs().filter((id) => !before.includes(id));
    assert.equal(created.length, 1, "expected exactly one new native job");
    const job = JSON.parse(fs.readFileSync(path.join(jobsDir, created[0], "result.json")));
    assert.equal(job.commit, sha);
    assert.equal(job.gate_commit, engine);
    assert.equal(job.workspace, workspace);
    return job;
  };
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  write("rust-toolchain.toml", '[toolchain]\nchannel = "1.100.1"\nprofile = "minimal"\ncomponents = ["rustfmt", "clippy"]\n');
  write("gate.json", JSON.stringify(plan, null, 2) + "\n");
  write("Cargo.toml", '[workspace]\nmembers = ["member"]\nresolver = "2"\n[package]\nname = "rk_native"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nvalue = { path = "member" }\n[profile.release]\nstrip = "symbols"\n');
  write("member/Cargo.toml", member);
  write("member/src/lib.rs", 'pub fn version() -> &\'static str { env!("CARGO_PKG_VERSION") }\n');
  write("src/main.rs", [
    'fn main() { println!("member {}", value::version()); }',
    '#[test]',
    'fn required_test() {',
    '    let mode = std::fs::read_to_string("mode.txt").unwrap();',
    '    println!("native-observation={mode}");',
    '    assert_eq!(mode, "pass");',
    '}',
    '',
  ].join("\n"));
  write("mode.txt", "pass");
  // Produce the initial lock once. The second resolution exercises the
  // shipped lock-maintenance command on a real existing, stale lock.
  execFileSync("cargo", ["generate-lockfile", "--offline"], { cwd: repo, env, stdio: "inherit" });
  const initial = commit("Valid locked member");
  const before = jobs();
  run(["--to", "preflight"], 0, /--to preflight: pass/, repo, initial);
  const lock = path.join(repo, "Cargo.lock");
  const lockDigest = hash(lock);
  // Cargo automatically adds this in-tree path dependency to the workspace.
  // Keep the root manifest identical so watching only the root misses it.
  write("member/Cargo.toml", member + '[dependencies]\nchild = { path = "child" }\n');
  write("member/src/lib.rs", "pub fn version() -> &'static str { child::version() }\n");
  write("member/child/Cargo.toml", '[package]\nname = "child"\nversion = "0.2.0"\nedition = "2021"\n');
  write("member/child/src/lib.rs", 'pub fn version() -> &\'static str { env!("CARGO_PKG_VERSION") }\n');
  const stale = commit("Add an in-tree dependency without refreshing the lock");
  run(["--to", "compile"], 1, /lock-native/, repo, stale);
  assert.equal(hash(lock), lockDigest, "preflight changed the source lock");
  assert.deepEqual(jobs(), before, "preflight or a stale lock admitted a compile");
  execFileSync(process.execPath, [release, "deps", "--cargo-lock", "--manifest", "../Cargo.toml", "--refresh-workspace"],
    { cwd: path.join(repo, "member"), env: { ...env, CARGO_NET_OFFLINE: "true" }, stdio: "inherit" });
  assert.match(fs.readFileSync(lock, "utf8"), /name = "child"/);
  assert.equal(git("diff", "--name-only"), "Cargo.lock", "the refresh edited a second source file");
  assert.notEqual(hash(lock), lockDigest);
  const valid = commit("Refresh only the lock");
  run(["--to", "preflight"], 0, /--to preflight: pass/, repo, valid);
  assert.deepEqual(jobs(), before);

  const stored = (sha) => readGateStored({ repo, env, commit: sha, workspace, to: "compile" });
  // This is the exact admission the Windows recipe calls, without starting
  // packaging or signing. Preflight alone cannot admit a compile consumer.
  const admission = () => doorRefusal({ cwd: repo, env, command: "win-package-recipe", stage: "compile" });
  assert.ok(admission(), "preflight alone admitted a compile");
  run(["--to", "compile"], 0, /--to compile: pass/, repo, valid);
  const cold = result(before, valid);
  assert.equal(cold.status, "pass");
  const testStep = (job) => job.steps.find((s) => s.name === "test:1");
  assert.match(fs.readFileSync(testStep(cold).log, "utf8"), /native-observation=pass/);
  assert.equal(admission(), null);
  const answer = stored(valid);
  assert.ok(answer.ok, answer.problems.join("\n"));
  assert.equal(answer.reply.to, "build");
  assert.equal(answer.entries.length, 1);
  const [entry] = answer.entries;
  assert.equal(entry.step, "build:1");
  assert.equal(entry.rel, "release/rk_native" + (process.platform === "win32" ? ".exe" : ""));
  const file = path.join(entry.folder, entry.rel);
  assert.equal(hash(file), entry.digest);
  assert.equal(execFileSync(file, [], { encoding: "utf8" }).trim(), "member 0.2.0");
  const warm = jobs();
  run(["--to", "compile"], 0, /--to compile: pass/, repo, valid);
  assert.deepEqual(jobs(), warm, "a warm request submitted work");
  assert.deepEqual(stored(valid).entries, answer.entries);
  assert.equal(admission(), null);
  for (const args of [["--workspace", "missing"], ["--workspace="], ["--workspace", workspace, "--workspace", workspace]]) {
    const r = spawnSync(env.RK_GATE, ["stored", ".", "--to", "build", "--commit", valid, ...args], { cwd: repo, env, encoding: "utf8" });
    assert.equal(r.status, 2, r.stderr);
    assert.equal(r.stdout, "");
    assert.match(r.stderr, /workspace/);
  }

  // One wrong byte, same length, same path, same commit. Restore the exact
  // original bytes before the independent output-free test failure below.
  const original = fs.readFileSync(file);
  const altered = Buffer.from(original);
  altered[altered.length - 1] ^= 1;
  const substituted = createHash("sha256").update(altered).digest("hex");
  try {
    fs.writeFileSync(file, altered);
    assert.equal(hash(file), substituted);
    const corrupt = stored(valid);
    assert.equal(corrupt.ok, false, "stored admitted a replaced executable");
    assert.equal(corrupt.reply.class_a, "pass");
    assert.ok(corrupt.reply.workspaces[workspace].not_stored.includes("build:1"));
    assert.match(admission(), /build:1/);
  } finally {
    fs.writeFileSync(file, original);
  }
  assert.equal(hash(file), entry.digest);
  assert.equal(stored(valid).ok, true);
  assert.equal(admission(), null);
  assert.deepEqual(jobs(), warm, "read-only admission submitted work");

  write("mode.txt", "fail");
  const failed = commit("Break only the required outputless test");
  run(["--to", "compile"], 1, /test:1/, repo, failed);
  const red = result(warm, failed);
  assert.equal(red.outcome, "code-failure");
  assert.equal(red.steps.find((s) => s.name === "build:1").status, "cached");
  assert.equal(testStep(red).status, "fail");
  assert.match(fs.readFileSync(testStep(red).log, "utf8"), /native-observation=fail/);
  assert.equal(hash(file), entry.digest, "the negative control needs intact build bytes");
  const denied = stored(failed);
  assert.equal(denied.ok, false);
  assert.equal(denied.reply.class_a, "pass");
  assert.ok(denied.reply.workspaces[workspace].not_stored.includes("test:1"), "stored must name the failed required step");
  assert.ok(admission(), "intact bytes overrode a failed required test");
  console.log("Native controls passed", process.platform, valid, entry.digest);
  return { initial, stale, valid, failed, executable: entry.digest, substituted };
}

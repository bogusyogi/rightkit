// L81/L131. Produce an actual .crate by the local RightKit recipe. Compile
// its contents and run its integration test with the packed gate. A folder
// name, job duration or successful exit alone says nothing about reuse.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { archiveTool } from "../registry-consumer.mjs";
import { OWNER_STEP } from "./gate-owner-step.mjs";

const name = "rk_archive_probe";
const stem = name + "-0.1.0";
const archive = "package/" + stem + ".crate";
const hash = file => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const read = file => JSON.parse(fs.readFileSync(file, "utf8"));
const toolchain = '[toolchain]\nchannel = "1.100.1"\nprofile = "minimal"\ncomponents = ["rustfmt", "clippy"]\n';
const inputs = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "src", "tests"];

function plan(b, build, tests = [], reads = inputs) {
  return {
    checks: [
      { id: "standard", standard: true },
      { id: "lock-archive", dir: ".", cmd: "cargo metadata --locked --offline --format-version 1", reads },
    ],
    workspaces: [{ id: name, dir: ".", reads, b, build, tests }],
  };
}

// The machine's standard (S5): 'b' lints and compiles the tests, and 'tests' runs them; only the release profile is built.
export function producerPlan(pack) {
  const b = ["cargo clippy --all-targets --release --locked --offline -- -D warnings", "cargo test --no-run --tests --release --locked --offline", "cargo package --list --locked --offline"];
  return plan(b, [{ cmd: pack, outputs: [archive] }], ["cargo test --tests --release --locked --offline"]);
}

// The consumer's step that compiles its library and test (gate-owner-step.mjs): its cache record is the owner the join checks.
export { OWNER_STEP };

// The consumer builds the archive's sources, unpacked as a member of its own workspace.
export function consumerPlan(alternate) {
  const flags = "--release --locked --offline --message-format=json" + (alternate ? " --features alternate" : "");
  const verify = "cargo test --test consumer " + flags;
  const lint = "cargo clippy --all-targets " + flags + " -- -D warnings";
  return plan([lint, verify + " --no-run"], ["cargo build --lib " + flags], [verify + " -- --nocapture"], ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", stem]);
}

function observe(step) {
  assert.equal(step.status, "pass", step.name);
  const log = fs.readFileSync(step.log, "utf8");
  const events = log.split(/\r?\n/).filter(line => line.startsWith("{")).map(line => JSON.parse(line));
  assert.deepEqual(events.filter(e => e.reason === "build-finished").map(e => e.success), [true], step.name);
  return { log, artifacts: events.filter(e => e.reason === "compiler-artifact") };
}

function library(artifacts, features, fresh) {
  const libs = artifacts.filter(a => a.target.name === name && a.target.kind.includes("lib"));
  assert.equal(libs.length, 1, "require one observation of the library");
  const [a] = libs;
  assert.equal(a.fresh, fresh, "unexpected compilation or reuse of " + a.package_id);
  assert.deepEqual(a.features, features);
  assert.equal(a.profile.test, false);
  const output = a.filenames.find(f => f.endsWith(".rlib"));
  assert.ok(output, "no library output");
  return { package: a.package_id, target: a.target, profile: a.profile, features, digest: hash(output) };
}

export async function cargoJourney({ pkg, env, run, engine }) {
  const shipped = file => import(pathToFileURL(path.join(pkg, file)));
  const { cargoPackageArgs } = await shipped("local-publish.mjs");
  const { readGateStored } = await shipped("gate-release-admission.mjs");
  const temp = fs.mkdtempSync(path.join(env.RUNNER_TEMP, "cargo-archive-"));
  const producer = path.join(temp, "producer");
  // The archive is unpacked as a member of the consumer's own workspace. Cargo names a path package's units by
  // its name, version and path from the workspace root; at the root of both checkouts the producer's and the
  // archive's units would be the same, and the gate refuses that (local-identity).
  const consumer = path.join(temp, "consumer");
  const unpacked = path.join(consumer, stem);
  const jobsDir = path.join(env.GATE_HOME, "jobs");
  const jobs = () => fs.existsSync(jobsDir) ? fs.readdirSync(jobsDir).sort() : [];
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8", windowsHide: true }).trim();
  const write = (repo, file, data) => fs.writeFileSync(path.join(repo, file), data);
  function init(repo) {
    git(repo, "init", "-q");
    git(repo, "config", "core.autocrlf", "false");
    write(repo, "rust-toolchain.toml", toolchain);
  }
  function execute(repo, config, title) {
    write(repo, "gate.json", JSON.stringify(config, null, 2) + "\n");
    git(repo, "add", ".");
    git(repo, "-c", "user.name=Gate acceptance", "-c", "user.email=gate@example.invalid", "commit", "-qm", title);
    const sha = git(repo, "rev-parse", "HEAD");
    const before = jobs();
    run(["--to", "compile"], 0, /--to compile: pass/, repo, sha);
    const created = jobs().filter(id => !before.includes(id));
    assert.equal(created.length, 1, title + ": expected a new job");
    const job = read(path.join(jobsDir, created[0], "result.json"));
    assert.equal(job.commit, sha);
    assert.equal(job.gate_commit, engine);
    assert.equal(job.workspace, name);
    assert.equal(job.status, "pass");
    assert.equal(fs.realpathSync(job.repo), fs.realpathSync(repo));
    return job;
  }

  fs.mkdirSync(path.join(producer, "src"), { recursive: true });
  fs.mkdirSync(path.join(producer, "tests"));
  init(producer);
  write(producer, "Cargo.toml", [
    "[package]", 'name = "' + name + '"', 'version = "0.1.0"', 'edition = "2021"',
    'include = ["src/**", "tests/**", "Cargo.lock"]',
    "[features]", "alternate = []", "[profile.release]", 'strip = "symbols"', "",
  ].join("\n"));
  write(producer, "src/lib.rs", 'pub fn alternate() -> bool { cfg!(feature = "alternate") }\n');
  write(producer, "tests/consumer.rs", [
    "#[test]", "fn package_works() {",
    '    assert_eq!(rk_archive_probe::alternate(), cfg!(feature = "alternate"));',
    '    println!("archive-observation={}", rk_archive_probe::alternate());',
    "}", "",
  ].join("\n"));
  execFileSync("cargo", ["generate-lockfile", "--offline"], { cwd: producer, env, windowsHide: true });

  // RightKit packages locally without implicit dev-profile verification.
  // Verify under the gate's release profile, from the archive, not the checkout.
  const pack = ["cargo", ...cargoPackageArgs(name, false, undefined, process.platform), "--offline"].join(" ");
  const made = execute(producer, producerPlan(pack), "Package source");
  const stored = readGateStored({ repo: producer, env, commit: made.commit, workspace: name, to: "compile" });
  assert.ok(stored.ok, stored.problems.join("\n"));
  assert.equal(stored.entries.length, 1);
  const [entry] = stored.entries;
  assert.equal(entry.rel, archive);
  const file = path.join(entry.folder, entry.rel);
  assert.equal(hash(file), entry.digest);
  fs.mkdirSync(consumer);
  execFileSync(archiveTool(), ["-xzf", file, "-C", consumer], { windowsHide: true });
  for (const rel of ["src/lib.rs", "tests/consumer.rs", "Cargo.lock"]) {
    assert.equal(hash(path.join(unpacked, rel)), hash(path.join(producer, rel)), rel);
  }
  init(consumer);
  write(consumer, "Cargo.toml", ["[workspace]", 'members = ["' + stem + '"]', 'resolver = "2"', "[profile.release]", 'strip = "symbols"', ""].join("\n"));
  fs.copyFileSync(path.join(unpacked, "Cargo.lock"), path.join(consumer, "Cargo.lock"));

  function variant(alternate) {
    const features = alternate ? ["alternate"] : [];
    const config = consumerPlan(alternate);
    const job = execute(consumer, config, alternate ? "Enable only alternate" : "Verify packaged crate");
    const step = id => job.steps.find(s => s.name === id);
    observe(step("b:1"));
    const build = step(OWNER_STEP);
    const compiled = observe(build);
    // The library and the integration test compile once, in 'b'; the release build and the test run reuse them.
    const unit = library(compiled.artifacts, features, false);
    const testsOf = phase => phase.artifacts.filter(a => a.target.name === "consumer" && a.target.kind.includes("test"));
    assert.deepEqual(testsOf(compiled).map(a => a.fresh), [false]);
    assert.equal(compiled.artifacts.length, 2);
    const released = observe(step("build:1"));
    assert.deepEqual(library(released.artifacts, features, true), unit);
    assert.equal(released.artifacts.length, 1);
    const tested = observe(step("test:1"));
    assert.deepEqual(library(tested.artifacts, features, true), unit);
    assert.deepEqual(testsOf(tested).map(a => a.fresh), [true]);
    assert.equal(tested.artifacts.length, 2);
    assert.ok(tested.log.includes("archive-observation=" + alternate), tested.log);

    const key = build.key;
    assert.match(key, /^[0-9a-f]{64}$/);
    const record = path.join(env.GATE_HOME, "cache", key.slice(0, 2), key + ".json");
    const owner = read(record);
    assert.equal(owner.job, job.id);
    assert.equal(owner.first_commit, job.commit);
    assert.equal(owner.status, "pass");
    assert.ok(owner.id.endsWith("/" + name + "/" + OWNER_STEP));
    const warm = jobs();
    run(["--to", "compile"], 0, /--to compile: pass/, consumer, job.commit);
    assert.deepEqual(jobs(), warm, "unchanged package scheduled work");
    assert.deepEqual(read(record), owner, "warm run replaced the cache owner");
    return { commit: job.commit, owner: owner.id, key, job: job.id, features, library: unit.digest };
  }

  const cold = variant(false);
  const changed = variant(true);
  assert.equal(git(consumer, "diff", "--name-only", cold.commit, changed.commit), "gate.json");
  assert.equal(changed.owner, cold.owner);
  assert.notEqual(changed.key, cold.key);
  assert.notEqual(changed.library, cold.library);
  assert.equal(hash(file), entry.digest);
  return { producer: made.commit, archive: entry.digest, cold, changed };
}

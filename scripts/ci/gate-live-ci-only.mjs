// A real ci-only request from each native qualification host. The child is a
// separate, immutable, byte-checked fixture revision, never a publisher route.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { validateHostedCacheProof } from "./gate-qualification.mjs";
import { archiveTool } from "./registry-consumer.mjs";

const sourceRoot = fileURLToPath(new URL("../../", import.meta.url));
const templates = path.join(sourceRoot, "docs/gate-acceptance/live-fixture");
export const LIVE_WORKFLOW = ".github/workflows/r22-qualification-proof.yml";
export const LIVE_CHILD_NAME = "Gate CI-only acceptance child";

// GitHub reports a run's rendered run-name as its "name", not the workflow's name. Render a workflow's
// run-name from the dispatch inputs; an expression other than an input is refused, not guessed.
export function renderedRunName(workflowText, inputs) {
  const template = /^run-name:\s*(.+)$/m.exec(workflowText)?.[1]?.trim();
  assert.ok(template, "the workflow names no run-name");
  return template.replace(/\$\{\{\s*([^}]*?)\s*\}\}/g, (_, expression) => {
    const input = /^inputs\.([A-Za-z0-9_]+)$/.exec(expression)?.[1];
    assert.ok(input && typeof inputs[input] === "string" && inputs[input].length > 0, `run-name expression ${expression} is not a given input`);
    return inputs[input];
  });
}

// The candidate parent of a live child: the qualification workflow, dispatched for this RightKit commit and still running.
export function isLiveParentRun(run, workflowText, commit) {
  return run.name === renderedRunName(workflowText, { admission_commit: commit }) && cleanWorkflow(run.path) === LIVE_WORKFLOW
    && run.head_sha === commit && run.event === "workflow_dispatch" && run.status === "in_progress";
}
const REPOSITORY = "bogusyogi/rightkit";
const sha = /^[0-9a-f]{40}$/;
const digest = /^[0-9a-f]{64}$/;
const decimal = /^[1-9]\d*$/;
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const hashFile = (file) => hash(fs.readFileSync(file));
const json = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
const writeJSON = (file, value) => fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n", { flag: "wx" });
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function boundedExit(ended, milliseconds) {
  let timer;
  try { return await Promise.race([ended, new Promise((resolve) => { timer = setTimeout(() => resolve("pending"), milliseconds); })]); }
  finally { clearTimeout(timer); }
}

function command(program, args, { cwd = sourceRoot, env = process.env, timeout = 120_000, evidenceFile } = {}) {
  const result = spawnSync(program, args, { cwd, env, encoding: "utf8", windowsHide: true,
    timeout, maxBuffer: 16 * 1024 * 1024 });
  if (evidenceFile) {
    fs.writeFileSync(evidenceFile, result.stdout ?? "", { flag: "wx" });
    fs.writeFileSync(evidenceFile + ".stderr", result.stderr ?? "", { flag: "wx" });
  }
  if (result.error) throw result.error;
  assert.equal(result.status, 0, `${path.basename(program)} ${args.slice(0, 3).join(" ")}: ${result.stderr ?? ""}`);
  return result.stdout;
}
function api(route, env, paginated = false) {
  return JSON.parse(command("gh", ["api", ...(paginated ? ["--paginate", "--slurp"] : []), route], { env }));
}
function list(route, field, env) {
  return api(route, env, true).flatMap((page) => {
    assert.ok(Array.isArray(page[field]), `GitHub omitted ${field}`);
    return page[field];
  });
}
function git(repo, ...args) { return command("git", args, { cwd: repo }).trim(); }
function cleanWorkflow(value) { return String(value ?? "").split("@")[0]; }
function reference(ref) {
  assert.match(ref, /^[A-Za-z0-9][A-Za-z0-9._/-]*$/);
  assert.ok(!ref.includes("..") && !ref.endsWith("/") && !ref.endsWith(".lock"));
  return ref;
}
function metadata(value) {
  assert.deepEqual(Object.keys(value).sort(), ["ref", "repository", "rightkit_commit", "rustright_commit", "schema"]);
  assert.equal(value.schema, "rightkit.gate-live-ci-fixture/1");
  assert.equal(value.repository, REPOSITORY);
  assert.match(value.rightkit_commit, sha);
  assert.match(value.rustright_commit, sha);
  reference(value.ref);
  return value;
}

function fixturePlan(ref) {
  const rustReads = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "native", "fixture.mjs", "ci/recheck.txt"];
  return {
    env: ["CI_ONLY_CHILD", "CI_ONLY_HOLD", "CI_ONLY_EVENTS", "CI_ONLY_READY", "CI_ONLY_RELEASE", "CI_ONLY_PROBE", "RR_REAL_GO", "RR_GO_LEDGER"],
    checks: [
      { id: "standard", standard: true },
      { id: "fixture", kind: "node", cmd: "node fixture.mjs check", reads: ["fixture.mjs", "ci-fixture.json"] },
      { id: "lock", kind: "cargo", cmd: "cargo metadata --locked --offline --format-version 1",
        reads: ["Cargo.toml", "Cargo.lock", "native/Cargo.toml", "rust-toolchain.toml"] },
    ],
    ci: { workflow: path.posix.basename(LIVE_WORKFLOW), ref },
    workspaces: [
      { id: "rust", dir: ".", kind: "cargo", one_pass: true, reads: rustReads,
        b: [{ cmd: "node fixture.mjs rust-build --no-run", reads: rustReads,
          outputs: ["release/rk_live{exe}", "required-test{exe}"] }],
        tests: [{ cmd: "node fixture.mjs rust-test", reads: ["native/mode.txt", "fixture.mjs"] }] },
      { id: "frontend", dir: "frontend", kind: "node", reads: ["frontend", "fixture.mjs"],
        b: [{ cmd: "node ../fixture.mjs node-build", outputs: ["web/app.mjs"] }],
        tests: ["node ../fixture.mjs node-test"] },
      { id: "qa", dir: "qa", kind: "go", toolchain: "go1.27.5", reads: ["qa"],
        tests: ["go test -trimpath -count=1 ."],
        inputs: [{ workspace: "rust", output: "release/rk_live{exe}" }, { workspace: "frontend", output: "web/app.mjs" }] },
    ],
  };
}

export function canonicalLiveFixture(value) {
  const info = metadata(value);
  const files = new Map();
  const walk = (directory, prefix = "") => {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const rel = prefix + entry.name;
      if (entry.isDirectory()) walk(path.join(directory, entry.name), rel + "/");
      else {
        assert.ok(entry.isFile(), `fixture template is not a regular file: ${rel}`);
        if (rel === "README.md") continue;
        const dest = rel === "workflow.yml" ? LIVE_WORKFLOW : rel;
        files.set(dest, fs.readFileSync(path.join(directory, entry.name)));
      }
    }
  };
  walk(templates);
  assert.ok(files.has(LIVE_WORKFLOW) && files.has("ci/child.mjs"));
  files.set("ci-fixture.json", Buffer.from(JSON.stringify(info, null, 2) + "\n"));
  files.set("gate.json", Buffer.from(JSON.stringify(fixturePlan(info.ref), null, 2) + "\n"));
  files.set(".gitattributes", Buffer.from("* text=auto eol=lf\n"));
  return files;
}

export function verifyLiveFixtureFiles(actual, info) {
  const expected = canonicalLiveFixture(info);
  assert.deepEqual([...actual.keys()].sort(), [...expected.keys()].sort(), "fixture has missing or unknown tracked files");
  for (const [name, bytes] of expected) {
    assert.ok(Buffer.isBuffer(actual.get(name)) && actual.get(name).equals(bytes), `fixture differs from this candidate's canonical bytes: ${name}`);
  }
  return expected.size;
}

export function materializeLiveFixture(destination, info) {
  const files = canonicalLiveFixture(info);
  fs.mkdirSync(destination); // Never overwrite another fixture or a checkout.
  for (const [name, bytes] of files) {
    const file = path.join(destination, ...name.split("/"));
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, bytes, { flag: "wx" });
  }
  return files.size;
}

function readCommittedFixture(repo, commit) {
  const names = command("git", ["ls-tree", "-r", "-z", commit], { cwd: repo }).split("\0").filter(Boolean);
  const files = new Map();
  for (const item of names) {
    const match = /^(100644) blob ([0-9a-f]{40})\t(.+)$/.exec(item);
    assert.ok(match, `fixture has a nonordinary tracked entry: ${item}`);
    const result = spawnSync("git", ["cat-file", "blob", match[2]], { cwd: repo, windowsHide: true, maxBuffer: 4 * 1024 * 1024 });
    if (result.error) throw result.error;
    assert.equal(result.status, 0);
    files.set(match[3], result.stdout);
  }
  return files;
}

function selfcheck() {
  const info = { schema: "rightkit.gate-live-ci-fixture/1", repository: REPOSITORY,
    rightkit_commit: "1".repeat(40), rustright_commit: "2".repeat(40), ref: "qualification/live-ci-only-source-control" };
  const good = canonicalLiveFixture(info);
  verifyLiveFixtureFiles(good, info);
  const changed = new Map(good);
  changed.set(LIVE_WORKFLOW, Buffer.concat([changed.get(LIVE_WORKFLOW), Buffer.from("# altered\n")]));
  assert.throws(() => verifyLiveFixtureFiles(changed, info), /canonical bytes/);
  const extra = new Map(good); extra.set("unknown.mjs", Buffer.from("export default true;"));
  assert.throws(() => verifyLiveFixtureFiles(extra, info), /unknown tracked files/);
  const missing = new Map(good); missing.delete("qa/consumer_test.go");
  assert.throws(() => verifyLiveFixtureFiles(missing, info), /missing or unknown/);
  assert.throws(() => canonicalLiveFixture({ ...info, invented: true }));
  const archives = [Buffer.from("release archive bytes"), Buffer.from("generator archive bytes")], inventory = Buffer.from("{\"schema\":1}\n");
  const expected = { commit: "1".repeat(40), tree: "2".repeat(40), run: "123", attempt: "1", versions: ["1.0.0", "2.0.0"], inventory_sha256: hash(inventory) };
  const units = ["@rightkit/release", "@rightkit/ci"].map((name, i) => ({ name, version: expected.versions[i],
    file: ["rightkit-release.tgz", "rightkit-ci.tgz"][i], sha256: hash(archives[i]), size: archives[i].length }));
  const candidate = new Map([
    ["packed/manifest.json", Buffer.from(JSON.stringify({ schema: 1, registry: "npm", commit: expected.commit, runId: expected.run, runAttempt: expected.attempt, units }))],
    ["packed/rightkit-release.tgz", archives[0]], ["packed/rightkit-ci.tgz", archives[1]],
    ["stored-admission.json", Buffer.from(JSON.stringify({ schema: "rightkit.gate-release-admission/1", ok: true,
      commit: expected.commit, tree: expected.tree, unit: units[0].name, version: units[0].version, archiveSha256: units[0].sha256,
      workspace: "release-package", step: "package:1", rel: units[0].file }))],
    ["stored-outputs.json", Buffer.from(JSON.stringify({ commit: expected.commit, to: "package", entries: units.map((unit) => ({
      workspace: "release-package", step: "package:1", rel: unit.file, sha256: unit.sha256 })) }))], ["testkit-manifest.json", inventory],
  ]);
  validateLiveCandidateFiles(candidate, expected);
  const oldLayout = new Map(candidate); oldLayout.set("rightkit-release.tgz", oldLayout.get("packed/rightkit-release.tgz")); oldLayout.delete("packed/rightkit-release.tgz");
  assert.throws(() => validateLiveCandidateFiles(oldLayout, expected), /artifact layout/);
  assert.throws(() => validateLiveCandidateFiles(candidate, { ...expected, attempt: "2" }));
  const changedArchive = new Map(candidate); changedArchive.set("packed/rightkit-ci.tgz", Buffer.from("changed"));
  assert.throws(() => validateLiveCandidateFiles(changedArchive, expected));
  console.log("Live source controls passed: canonical byte changes and exact producer layout/run/pair/digests");
}

function readEvents(file) {
  if (!fs.existsSync(file)) return [];
  return fs.readFileSync(file, "utf8").trim().split(/\r?\n/).filter(Boolean).map((line) => JSON.parse(line));
}
function jobs(home) {
  const directory = path.join(home, "jobs");
  return fs.existsSync(directory) ? fs.readdirSync(directory).sort() : [];
}
function assertNoGoCompile(file) {
  const calls = readEvents(file).filter(({ args }) => args.some((word) => ["build", "test", "run", "install", "tool"].includes(word)));
  assert.deepEqual(calls, [], "ci-only reached the actual Go driver for a compiling action");
}
function copyFloor(from, to) {
  fs.mkdirSync(to);
  fs.copyFileSync(path.join(from, "floor.json"), path.join(to, "floor.json"), fs.constants.COPYFILE_EXCL);
}

// The producer publishes a pair under packed/, plus its real stored-output
// admission. A legacy flat archive/admission layout is never an alternative.
export function validateLiveCandidateFiles(files, expected) {
  const names = ["packed/manifest.json", "packed/rightkit-release.tgz", "packed/rightkit-ci.tgz",
    "stored-admission.json", "stored-outputs.json", "testkit-manifest.json"];
  assert.deepEqual([...files.keys()].sort(), names.sort(), "candidate artifact layout differs from the actual producer");
  const read = (name) => JSON.parse(files.get(name));
  const manifest = read("packed/manifest.json"), admission = read("stored-admission.json"), stored = read("stored-outputs.json");
  assert.equal(manifest.schema, 1); assert.equal(manifest.registry, "npm");
  assert.equal(manifest.commit, expected.commit); assert.equal(manifest.runId, expected.run); assert.equal(manifest.runAttempt, expected.attempt);
  assert.deepEqual(manifest.units.map((unit) => unit.name), ["@rightkit/release", "@rightkit/ci"]);
  assert.deepEqual(manifest.units.map((unit) => unit.file), ["rightkit-release.tgz", "rightkit-ci.tgz"]);
  assert.equal(stored.commit, expected.commit); assert.equal(stored.to, "package"); assert.equal(stored.entries.length, 2);
  for (const [i, unit] of manifest.units.entries()) {
    const bytes = files.get("packed/" + unit.file);
    assert.equal(unit.version, expected.versions[i]); assert.equal(unit.sha256, hash(bytes)); assert.equal(unit.size, bytes.length);
    const entries = stored.entries.filter((row) => row.rel === unit.file && row.sha256 === unit.sha256 && row.workspace === "release-package");
    assert.equal(entries.length, 1, `${unit.name} is not exactly one gate-stored output`);
    assert.ok(typeof entries[0].step === "string" && entries[0].step !== "");
  }
  assert.equal(admission.schema, "rightkit.gate-release-admission/1"); assert.equal(admission.ok, true);
  assert.equal(admission.commit, expected.commit); assert.equal(admission.tree, expected.tree);
  assert.equal(admission.unit, "@rightkit/release"); assert.equal(admission.version, expected.versions[0]);
  assert.equal(admission.archiveSha256, manifest.units[0].sha256);
  assert.equal(admission.workspace, "release-package"); assert.equal(admission.rel, "rightkit-release.tgz");
  assert.equal(admission.step, stored.entries.find((row) => row.rel === admission.rel).step);
  assert.equal(hash(files.get("testkit-manifest.json")), expected.inventory_sha256);
  return manifest;
}

function directoryFiles(root) {
  const files = new Map();
  function walk(directory, prefix = "") {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const name = prefix + entry.name;
      if (entry.isDirectory()) walk(path.join(directory, entry.name), name + "/");
      else {
        assert.ok(entry.isFile(), `nonordinary candidate artifact entry: ${name}`);
        files.set(name, fs.readFileSync(path.join(directory, entry.name)));
      }
    }
  }
  walk(root);
  return files;
}

function candidateExpectations(parent, engineRepo) {
  return { ...parent,
    versions: [json(path.join(sourceRoot, "packages/release/package.json")).version, json(path.join(sourceRoot, "packages/ci/package.json")).version],
    inventory_sha256: hashFile(path.join(engineRepo, "testkit/manifest.json")) };
}

// Read-only admission before any package/tool build: fetch public Git bytes,
// never execute the fixture, and compare its entire tracked tree with this
// candidate's canonical templates. The native live route repeats it later.
export async function verifyLiveFixtureRevision(fixtureCommit, engine, env = process.env) {
  for (const value of [fixtureCommit, engine, env.GITHUB_SHA]) assert.match(value, sha);
  assert.equal(env.GITHUB_REPOSITORY, REPOSITORY);
  assert.equal(git(sourceRoot, "rev-parse", "HEAD"), env.GITHUB_SHA);
  assert.equal((await import(pathToFileURL(path.join(sourceRoot, "packages/release/gate/gate-pin.mjs")))).GATE_COMMIT, engine);
  const root = fs.mkdtempSync(path.join(env.RUNNER_TEMP, "live-ci-only-"));
  const fixture = path.join(root, "fixture"); fs.mkdirSync(fixture);
  git(fixture, "init", "-q");
  git(fixture, "remote", "add", "origin", `https://github.com/${REPOSITORY}.git`);
  git(fixture, "fetch", "--no-tags", "--depth=2", "origin", fixtureCommit);
  git(fixture, "checkout", "--detach", "-q", "FETCH_HEAD");
  assert.equal(git(fixture, "rev-parse", "HEAD"), fixtureCommit);
  const tree = git(fixture, "rev-parse", "HEAD^{tree}");
  const info = metadata(json(path.join(fixture, "ci-fixture.json")));
  assert.equal(info.rightkit_commit, env.GITHUB_SHA); assert.equal(info.rustright_commit, engine);
  verifyLiveFixtureFiles(readCommittedFixture(fixture, fixtureCommit), info);
  const refRoute = `repos/${REPOSITORY}/git/ref/heads/${info.ref.split("/").map(encodeURIComponent).join("/")}`;
  assert.equal(api(refRoute, env).object.sha, fixtureCommit, "fixture ref moved from the supplied immutable revision");
  return { root, fixture, info, tree, refRoute, commit: fixtureCommit };
}

export async function liveCIOnly({ pkg, env, engine, archiveSha256, fixtureCommit, probe, go, output }) {
  assert.equal(env.GITHUB_ACTIONS, "true", "live acceptance requires the actual hosted environment");
  assert.ok(["win32", "darwin"].includes(process.platform));
  assert.equal(env.GITHUB_REPOSITORY, REPOSITORY);
  assert.ok(Boolean(env.GH_TOKEN) !== Boolean(env.GITHUB_TOKEN), "provide one dispatch credential only to this step");
  for (const value of [fixtureCommit, engine, env.GITHUB_SHA]) assert.match(value, sha);
  for (const value of [env.GITHUB_RUN_ID, env.GITHUB_RUN_ATTEMPT]) assert.match(value, decimal);
  assert.match(archiveSha256, digest);
  assert.equal(git(sourceRoot, "rev-parse", "HEAD"), env.GITHUB_SHA);
  const manifest = json(path.join(pkg, "package.json"));
  const entry = path.join(pkg, manifest.bin["rightkit-gate"]);
  assert.equal((await import(pathToFileURL(path.join(pkg, "gate/gate-pin.mjs")))).GATE_COMMIT, engine);
  const { root, fixture, info, tree, refRoute } = await verifyLiveFixtureRevision(fixtureCommit, engine, env);
  const evidence = path.join(path.dirname(output), "live-ci-evidence"); fs.mkdirSync(evidence, { recursive: true });
  console.log("Live ci-only evidence", evidence);

  const home = path.join(root, "request-home"), holderHome = path.join(root, "holder-home");
  copyFloor(env.GATE_HOME, home); copyFloor(env.GATE_HOME, holderHome);
  const ready = path.join(root, "holder-ready.json"), release = path.join(root, "holder-release");
  const probeRequest = path.join(root, "holder-probe");
  const events = path.join(root, "events.jsonl"), goCalls = path.join(root, "go-calls.jsonl");
  const observers = path.join(root, "observed-tools"); fs.mkdirSync(observers);
  fs.copyFileSync(probe, path.join(observers, "go" + (process.platform === "win32" ? ".exe" : "")));
  if (process.platform !== "win32") fs.chmodSync(path.join(observers, "go"), 0o755);
  const requestEnv = { ...env, GATE_HOME: home, CI_ONLY_CHILD: "0", CI_ONLY_HOLD: "0", CI_ONLY_EVENTS: events,
    CI_ONLY_READY: ready, CI_ONLY_RELEASE: release, CI_ONLY_PROBE: probeRequest, RR_REAL_GO: go, RR_GO_LEDGER: goCalls };
  const pathKeys = Object.keys(requestEnv).filter((name) => name.toUpperCase() === "PATH");
  assert.equal(pathKeys.length, 1, "ambiguous inherited executable search path");
  const inheritedPath = requestEnv[pathKeys[0]];
  delete requestEnv[pathKeys[0]];
  requestEnv.PATH = observers + path.delimiter + inheritedPath;
  command("go", ["version"], { cwd: fixture, env: requestEnv });
  assert.ok(readEvents(goCalls).some((row) => row.args.length === 1 && row.args[0] === "version"), "the actual Go observer was not selected");
  const holderEnv = { ...requestEnv, GATE_HOME: holderHome, CI_ONLY_HOLD: "1", CI_ONLY_EVENTS: path.join(root, "holder-events.jsonl") };
  delete holderEnv.GH_TOKEN; delete holderEnv.GITHUB_TOKEN;
  const requestPaths = JSON.parse(command(env.RK_GATE, ["paths", "--json"], { env: requestEnv }));
  const holderPaths = JSON.parse(command(env.RK_GATE, ["paths", "--json"], { env: holderEnv }));
  assert.notEqual(requestPaths.home, holderPaths.home, "live request and holder must use different gate homes");
  for (const name of ["build_dir", "compile_lane_lock", "local_identities_file", "unit_use_dir"]) {
    assert.ok(path.isAbsolute(requestPaths[name]), `engine omitted its real ${name}`);
    assert.equal(requestPaths[name], holderPaths[name], `separate homes do not share the account ${name}`);
  }
  writeJSON(path.join(evidence, "engine-paths.json"), { request: requestPaths, holder: holderPaths });
  const holderLog = fs.openSync(path.join(evidence, "holder.log"), "wx");
  const holder = spawn(env.RK_GATE, ["ci", fixture, "--to", "b", "--workspace", "rust", "--commit", fixtureCommit, "--json"],
    { cwd: fixture, env: holderEnv, stdio: ["ignore", holderLog, holderLog], windowsHide: true });
  let holderError;
  const ended = new Promise((resolve) => {
    holder.once("error", (error) => { holderError = error; resolve("spawn-error"); });
    holder.once("close", (code) => resolve(code));
  });
  let holderJob;
  try {
    for (const until = Date.now() + 45_000; !fs.existsSync(ready);) {
      if (holderError) throw holderError;
      assert.equal(holder.exitCode, null, "the second home's actual lane holder exited before readiness");
      assert.ok(Date.now() < until, "the second home's lane was never observed held");
      await pause(100);
    }
    const authority = json(ready).authority;
    assert.equal(authority.allowed, true);
    assert.equal(authority.workspace, "rust");
    holderJob = authority.job;
    assert.ok(typeof holderJob === "string" && holderJob !== "");
    const requests = [];
    let first;
    for (let attempt = 0; attempt < 2; attempt++) {
      assert.equal(holder.exitCode, null, "the holder released its lane before ci-only");
      const raw = command(process.execPath, [entry, "--to", "ci-only", "--repo", fixture, "--commit", fixtureCommit, "--json"],
        { cwd: fixture, env: requestEnv, timeout: 25 * 60_000, evidenceFile: path.join(evidence, `request-${attempt + 1}.json`) });
      const answer = JSON.parse(raw), start = answer.dispatch;
      assert.equal(answer.to, "ci-only"); assert.equal(answer.commit, fixtureCommit);
      assert.equal(answer.tree, tree); assert.equal(answer.class_a?.status, "pass");
      assert.equal(answer.class_a?.counts?.total, 3); assert.equal(answer.class_a?.counts?.skipped, 0);
      assert.deepEqual(answer.jobs, []); assert.equal((answer.go_qa ?? []).length, 0);
      assert.equal(answer.door?.stage, "ci-only"); assert.equal(answer.door?.exit_code, 0);
      assert.equal(answer.door?.engine_commit, engine); assert.equal(answer.door?.engine_sha256, hashFile(env.RK_GATE));
      assert.ok(start && start.status === "dispatched" && start.commit === fixtureCommit && start.tree === tree);
      assert.equal(Boolean(start.reused), attempt === 1, "the repeated request did not reuse its actual bound run");
      const current = { request_id: start.run_id, workflow_run_id: String(start.workflow_run_id), workflow_attempt: "1",
        stage: "ci-only", class_a: "pass", checks_total: answer.class_a.counts.total, checks_skipped: 0,
        local_jobs: 0, go_qa: 0, reused: Boolean(start.reused) };
      assert.match(current.workflow_run_id, decimal);
      if (first) {
        assert.equal(current.request_id, first.request_id);
        assert.equal(current.workflow_run_id, first.workflow_run_id);
      } else first = current;
      requests.push(current);
      // A synchronous launcher wait delays Node's exit callbacks. Ask the
      // still-running step for fresh real lease authorization after each wait.
      const nonce = `after-${attempt + 1}`;
      fs.writeFileSync(probeRequest, nonce);
      for (const until = Date.now() + 15_000; json(ready).nonce !== nonce;) {
        if (holderError) throw holderError;
        assert.equal(holder.exitCode, null, "the real lane holder ended during ci-only");
        assert.ok(Date.now() < until, "holder did not provide fresh compile authority after ci-only");
        await pause(100);
      }
      const held = json(ready);
      assert.equal(held.authority.allowed, true); assert.equal(held.authority.job, holderJob);
      assert.equal(held.authority.commit, fixtureCommit); assert.equal(held.authority.workspace, "rust");
      writeJSON(path.join(evidence, `held-after-${attempt + 1}.json`), held);
      assert.equal(holder.exitCode, null, "ci-only only completed after releasing the local compile lane");
      assert.deepEqual(jobs(home), [], "ci-only left local job records");
      assertNoGoCompile(goCalls);
    }
    const observed = readEvents(events);
    assert.ok(observed.length > 0 && observed.every((row) => row.kind === "preflight" && row.token_exposure === false),
      "local work or a leaked dispatch credential reached the fixture");
    const childRun = api(`repos/${REPOSITORY}/actions/runs/${first.workflow_run_id}`, env);
    assert.equal(String(childRun.id), first.workflow_run_id); assert.equal(String(childRun.run_attempt), "1");
    assert.equal(childRun.name, renderedRunName(fs.readFileSync(path.join(templates, "workflow.yml"), "utf8"), { request_id: first.request_id }));
    assert.ok(childRun.name.startsWith(LIVE_CHILD_NAME + " ")); assert.equal(cleanWorkflow(childRun.path), LIVE_WORKFLOW);
    assert.equal(childRun.head_sha, fixtureCommit); assert.equal(childRun.event, "workflow_dispatch");
    assert.equal(childRun.status, "completed"); assert.equal(childRun.conclusion, "success");
    const matching = list(`repos/${REPOSITORY}/actions/workflows/${path.posix.basename(LIVE_WORKFLOW)}/runs?head_sha=${fixtureCommit}&event=workflow_dispatch&per_page=100`, "workflow_runs", env)
      .filter((run) => String(run.display_title ?? "").split(/\s+/).includes(first.request_id));
    assert.equal(matching.length, 1, "one request produced multiple live workflow runs");
    assert.equal(String(matching[0].id), first.workflow_run_id);
    const artifactName = `gate-ci-only-child-${first.workflow_run_id}-1`;
    const artifacts = list(`repos/${REPOSITORY}/actions/runs/${first.workflow_run_id}/artifacts?per_page=100`, "artifacts", env)
      .filter((a) => a.name === artifactName && !a.expired);
    assert.equal(artifacts.length, 1, "the actual child omitted or duplicated its proof artifact");
    assert.equal(artifacts[0].workflow_run?.head_sha, fixtureCommit);
    const downloaded = path.join(root, "child-report"); fs.mkdirSync(downloaded);
    command("gh", ["run", "download", first.workflow_run_id, "--repo", REPOSITORY, "--name", artifactName, "--dir", downloaded], { env });
    const childBytes = fs.readFileSync(path.join(downloaded, "report.json"));
    const child = JSON.parse(childBytes);
    const parent = { repository: REPOSITORY, workflow: LIVE_WORKFLOW, run: env.GITHUB_RUN_ID,
      attempt: env.GITHUB_RUN_ATTEMPT, commit: env.GITHUB_SHA, tree: git(sourceRoot, "rev-parse", "HEAD^{tree}") };
    assert.equal(child.schema, "rightkit.gate-live-ci-only-child/1"); assert.equal(child.ok, true);
    assert.deepEqual(child.parent, { ...parent, archive_sha256: archiveSha256 });
    assert.equal(child.request_id, first.request_id); assert.equal(child.commit, fixtureCommit); assert.equal(child.tree, tree);
    assert.equal(child.archive_sha256, archiveSha256); assert.equal(child.engine.commit, engine);
    assert.deepEqual(child.run, { id: first.workflow_run_id, attempt: "1", workflow: LIVE_WORKFLOW, event: "workflow_dispatch" });
    assert.deepEqual(child.outcomes, { preflight: "pass", rust_build: "pass", rust_test: "pass", node_build: "pass", node_test: "pass", go_test: "pass" });
    assert.deepEqual(child.counts, { jobs: 2, go_qa: 1, rust_test_observations: 1, frontend_test_observations: 1, go_test_observations: 1, skipped: 0 });
    for (const value of [child.engine.sha256, child.engine.checker_sha256, child.products.rust_sha256, child.products.frontend_sha256]) assert.match(value, digest);
    validateHostedCacheProof(child.cache, child);
    const actualJobs = list(`repos/${REPOSITORY}/actions/runs/${first.workflow_run_id}/attempts/1/jobs?per_page=100`, "jobs", env);
    assert.equal(actualJobs.length, 3, "the child cache proof must come from three actual jobs");
    for (const phase of child.cache.phases) {
      const matches = actualJobs.filter((job) => String(job.id) === phase.job_id && job.name === phase.job);
      assert.equal(matches.length, 1); assert.equal(matches[0].status, "completed"); assert.equal(matches[0].conclusion, "success");
    }
    assert.equal(api(refRoute, env).object.sha, fixtureCommit, "fixture ref changed during live acceptance");
    const report = { schema: "rightkit.gate-live-ci-only/1", ok: true, platform: process.platform, parent,
      fixture: { commit: fixtureCommit, tree, ref: info.ref }, archive_sha256: archiveSha256,
      engine: { commit: engine, sha256: hashFile(env.RK_GATE) }, requests,
      child: { run_id: first.workflow_run_id, attempt: "1", workflow: LIVE_WORKFLOW, head_sha: fixtureCommit, tree,
        event: "workflow_dispatch", conclusion: "success", artifact_id: String(artifacts[0].id), artifact_name: artifactName,
        report_sha256: hash(childBytes), report: child },
      observations: { held_other_home: true, holder_job: holderJob, local_job_count: 0, local_work_events: 0,
        go_compile_calls: 0, token_exposure: false } };
    fs.mkdirSync(path.dirname(output), { recursive: true });
    fs.writeFileSync(path.join(path.dirname(output), "dispatch-child.json"), childBytes, { flag: "wx" });
    writeJSON(output, report);
    console.log("Live ci-only accepted", process.platform, fixtureCommit, first.workflow_run_id, archiveSha256);
    return report;
  } finally {
    fs.writeFileSync(release, "release\n");
    const done = await boundedExit(ended, 10_000);
    if (done === "pending" && holderJob) {
      command(env.RK_GATE, ["cancel", holderJob], { cwd: fixture, env: holderEnv, timeout: 15_000 });
      assert.notEqual(await boundedExit(ended, 10_000), "pending", "owned live holder did not terminate");
    } else if (done === "pending") {
      holder.kill();
      throw new Error("live holder started no observable job and failed to terminate");
    }
    fs.closeSync(holderLog);
    for (const [file, name] of [[events, "client-events.jsonl"], [goCalls, "go-calls.jsonl"], [holderEnv.CI_ONLY_EVENTS, "holder-events.jsonl"]]) {
      if (fs.existsSync(file)) fs.copyFileSync(file, path.join(evidence, name));
    }
  }
}

export async function prepareLiveChild(fixture, env = process.env) {
  assert.equal(env.GITHUB_ACTIONS, "true"); assert.equal(env.GITHUB_REPOSITORY, REPOSITORY);
  assert.equal(env.GITHUB_EVENT_NAME, "workflow_dispatch"); assert.equal(env.GITHUB_RUN_ATTEMPT, "1");
  const info = metadata(json(path.join(fixture, "ci-fixture.json")));
  assert.equal(git(sourceRoot, "rev-parse", "HEAD"), info.rightkit_commit);
  const commit = git(fixture, "rev-parse", "HEAD"), tree = git(fixture, "rev-parse", "HEAD^{tree}");
  assert.equal(commit, env.EXPECTED_SHA); assert.equal(commit, env.GITHUB_SHA); assert.equal(tree, env.EXPECTED_TREE);
  assert.equal(env.GITHUB_REF, "refs/heads/" + info.ref);
  assert.match(env.REQUEST_ID, /^[A-Za-z0-9][A-Za-z0-9._-]*$/);
  verifyLiveFixtureFiles(readCommittedFixture(fixture, commit), info);
  const bindPath = `repos/${REPOSITORY}/git/ref/rightkit-gate-starts/${env.REQUEST_ID}`;
  let ref;
  for (const until = Date.now() + 60_000; !ref;) {
    try { ref = api(bindPath, env); } catch (error) {
      if (Date.now() >= until) throw error;
      await pause(1000);
    }
  }
  const boundCommit = api(`repos/${REPOSITORY}/git/commits/${ref.object.sha}`, env);
  assert.equal(boundCommit.tree.sha, tree);
  const binding = JSON.parse(boundCommit.message);
  assert.deepEqual(binding, { schema: "rightkit.gate-start/1", repo: REPOSITORY, workflow: LIVE_WORKFLOW,
    ref: env.GITHUB_REF, sha: commit, tree, request_id: env.REQUEST_ID, run: { id: Number(env.GITHUB_RUN_ID), attempt: 1 } });
  const parentWorkflow = fs.readFileSync(path.join(sourceRoot, LIVE_WORKFLOW), "utf8");
  assert.ok(!renderedRunName(parentWorkflow, { admission_commit: info.rightkit_commit }).startsWith(LIVE_CHILD_NAME));
  const parents = list(`repos/${REPOSITORY}/actions/workflows/${path.posix.basename(LIVE_WORKFLOW)}/runs?head_sha=${info.rightkit_commit}&event=workflow_dispatch&status=in_progress&per_page=100`, "workflow_runs", env)
    .filter((run) => isLiveParentRun(run, parentWorkflow, info.rightkit_commit));
  assert.equal(parents.length, 1, "live fixture must have exactly one authentic active candidate parent");
  const [parentRun] = parents;
  const run = String(parentRun.id), attempt = String(parentRun.run_attempt);
  assert.match(run, decimal); assert.match(attempt, decimal);
  const producer = list(`repos/${REPOSITORY}/actions/runs/${run}/attempts/${attempt}/jobs?per_page=100`, "jobs", env)
    .filter((job) => job.name === "candidate-admission");
  assert.equal(producer.length, 1); assert.equal(producer[0].status, "completed"); assert.equal(producer[0].conclusion, "success");
  const artifactName = `gate-package-${info.rightkit_commit}-${attempt}`;
  const artifacts = list(`repos/${REPOSITORY}/actions/runs/${run}/artifacts?per_page=100`, "artifacts", env)
    .filter((a) => a.name === artifactName && !a.expired);
  assert.equal(artifacts.length, 1); assert.equal(artifacts[0].workflow_run?.head_sha, info.rightkit_commit);
  const candidate = path.join(env.RUNNER_TEMP, "live-parent-candidate"); fs.mkdirSync(candidate);
  command("gh", ["run", "download", run, "--repo", REPOSITORY, "--name", artifactName, "--dir", candidate], { env });
  const archive = path.join(candidate, "packed/rightkit-release.tgz"), generatorArchive = path.join(candidate, "packed/rightkit-ci.tgz");
  const archiveSHA = hashFile(archive), parentTree = git(sourceRoot, "rev-parse", "HEAD^{tree}");
  const parent = { repository: REPOSITORY, workflow: LIVE_WORKFLOW, run, attempt,
    commit: info.rightkit_commit, tree: parentTree, archive_sha256: archiveSHA };
  const expected = candidateExpectations(parent, path.join(path.dirname(fixture), "rustright"));
  validateLiveCandidateFiles(directoryFiles(candidate), expected);
  const prepared = { schema: "rightkit.gate-live-child-prepared/1", parent, fixture: path.resolve(fixture),
    info, commit, tree, request_id: env.REQUEST_ID, child_run: env.GITHUB_RUN_ID, archive, archive_sha256: archiveSHA,
    generator_archive: generatorArchive, generator_sha256: hashFile(generatorArchive), candidate, candidate_expected: expected };
  writeJSON(path.join(env.RUNNER_TEMP, "live-child-prepared.json"), prepared);
  console.log("Bound live child to original parent artifact", run, attempt, info.rightkit_commit, archiveSHA);
  return prepared;
}

export async function runLiveChild(fixture, env = process.env) {
  assert.equal(process.platform, "linux");
  const prepared = json(path.join(env.RUNNER_TEMP, "live-child-prepared.json"));
  assert.equal(path.resolve(fixture), prepared.fixture);
  assert.equal(git(fixture, "rev-parse", "HEAD"), prepared.commit);
  assert.equal(git(sourceRoot, "rev-parse", "HEAD"), prepared.info.rightkit_commit);
  assert.equal(hashFile(prepared.archive), prepared.archive_sha256);
  assert.ok(!env.GH_TOKEN && !env.GITHUB_TOKEN, "child compilation receives no API credential");
  const work = path.join(env.RUNNER_TEMP, "live-child"); fs.mkdirSync(work, { recursive: true });
  const unpacked = path.join(env.RUNNER_TEMP, "live-unpacked");
  if (!fs.existsSync(unpacked)) {
    fs.mkdirSync(unpacked);
    command(archiveTool(), ["-xzf", prepared.archive, "-C", unpacked], { env });
  }
  const pkg = path.join(unpacked, "package"), manifest = json(path.join(pkg, "package.json"));
  assert.equal(manifest.name, "@rightkit/release");
  assert.equal((await import(pathToFileURL(path.join(pkg, "gate/gate-pin.mjs")))).GATE_COMMIT, prepared.info.rustright_commit);
  const { GATE_FLOOR_SCRIPT } = await import(pathToFileURL(path.join(env.RUNNER_TEMP, "live-generator/package/manifest.mjs")));
  command(process.execPath, ["--input-type=commonjs", "-e", GATE_FLOOR_SCRIPT], { env });
  const gate = path.join(env.RUNNER_TEMP, "gate-bin", "gate"), checker = path.join(env.RUNNER_TEMP, "gate-bin", "gate-standard");
  assert.match(command(gate, ["version"], { env }), new RegExp(` ${prepared.info.rustright_commit}\\s*$`));
  const childEnv = { ...env, GATE_HOME: path.join(env.RUNNER_TEMP, "gate-home"), RK_GATE: gate,
    CI_ONLY_CHILD: "1", CI_ONLY_HOLD: "0", CI_ONLY_EVENTS: path.join(work, "events.jsonl") };
  const raw = command(process.execPath, [path.join(pkg, manifest.bin["rightkit-gate"]), "--to", "compile",
    "--repo", fixture, "--commit", prepared.commit, "--json"], { cwd: fixture, env: childEnv, timeout: 12 * 60_000,
      evidenceFile: path.join(work, "compile.json") });
  const reply = JSON.parse(raw);
  assert.equal(reply.commit, prepared.commit); assert.equal(reply.tree, prepared.tree);
  assert.equal(reply.class_a?.status, "pass"); assert.equal(reply.class_a?.counts?.skipped, 0);
  assert.equal(reply.door?.exit_code, 0); assert.equal(reply.door?.engine_commit, prepared.info.rustright_commit);
  assert.equal(reply.door?.engine_sha256, hashFile(gate)); assert.equal(reply.door?.stage, "compile");
  assert.ok(reply.dispatch == null, "compile unexpectedly dispatched CI"); assert.equal(reply.jobs.length, 2);
  const results = reply.results ?? reply.job_results;
  assert.ok(Array.isArray(results));
  assert.deepEqual(results.map((row) => row.workspace).sort(), ["frontend", "rust"]);
  assert.ok(results.every((row) => row.status === "pass" && row.steps.every((step) => step.status === "pass")));
  assert.equal(reply.go_qa.length, 1); assert.equal(reply.go_qa[0].status, "pass");
  const observations = readEvents(childEnv.CI_ONLY_EVENTS);
  for (const kind of ["preflight", "rust-built", "rust-tested", "node-built", "node-tested", "go-tested"]) {
    assert.equal(observations.filter((row) => row.kind === kind).length, 1, `missing or repeated real ${kind} observation`);
  }
  assert.equal(observations.find((row) => row.kind === "preflight").token_exposure, false);
  assert.ok(observations.every((row) => row.commit === prepared.commit));
  const rust = results.find((row) => row.workspace === "rust"), frontend = results.find((row) => row.workspace === "frontend");
  const rustFile = path.join(rust.target, "release", "rk_live"), frontendFile = path.join(frontend.target, "web", "app.mjs");
  assert.equal(command(rustFile, [], { cwd: fixture, env: childEnv }).trim(), "rust:live");
  assert.equal(command(process.execPath, [frontendFile], { cwd: fixture, env: childEnv }).trim(), "frontend:live");
  const report = { schema: "rightkit.gate-live-ci-only-child/1", ok: true, parent: prepared.parent,
    request_id: prepared.request_id, commit: prepared.commit, tree: prepared.tree,
    engine: { commit: prepared.info.rustright_commit, sha256: hashFile(gate), checker_sha256: hashFile(checker) },
    run: { id: prepared.child_run, attempt: "1", workflow: LIVE_WORKFLOW, event: "workflow_dispatch" },
    archive_sha256: prepared.archive_sha256,
    outcomes: { preflight: "pass", rust_build: "pass", rust_test: "pass", node_build: "pass", node_test: "pass", go_test: "pass" },
    counts: { jobs: 2, go_qa: 1, rust_test_observations: 1, frontend_test_observations: 1, go_test_observations: 1, skipped: 0 },
    products: { rust_sha256: hashFile(rustFile), frontend_sha256: hashFile(frontendFile) } };
  writeJSON(path.join(work, "report.json"), report);
  console.log("Actual live child compiled and tested original parent package", prepared.child_run, prepared.commit, prepared.archive_sha256);
  return report;
}

const CACHE_FIELDS = ["cache_dir", "artifacts_dir", "builds_dir", "build_dir", "local_identities_file", "unit_use_dir"];
const CACHE_IGNORED = new Set([".cargo-lock", ".cargo-build-lock"]);
const cacheKey = (phase, env) => `rightkit-live-rust-${env.GITHUB_RUN_ID}-${env.GITHUB_RUN_ATTEMPT}-${phase}`;
const phaseName = (phase) => { assert.ok(["A", "B", "C"].includes(phase), "unknown hosted cache phase"); return phase; };
const childStateFile = (env) => path.join(env.RUNNER_TEMP, "live-child-state.json");

function cacheSnapshot(paths) {
  const files = [];
  const visit = (file, name) => {
    const stat = fs.lstatSync(file);
    if (stat.isDirectory()) {
      for (const entry of fs.readdirSync(file).sort()) {
        if (!CACHE_IGNORED.has(entry)) visit(path.join(file, entry), name + "/" + entry);
      }
    } else if (stat.isSymbolicLink()) {
      const target = fs.readlinkSync(file);
      files.push({ path: name, kind: "link", size: Buffer.byteLength(target), sha256: hash(target) });
    } else {
      assert.ok(stat.isFile(), `cache contains a nonordinary entry: ${name}`);
      files.push({ path: name, kind: "file", size: stat.size, sha256: hashFile(file) });
    }
  };
  for (const field of CACHE_FIELDS) if (fs.existsSync(paths[field])) visit(paths[field], field);
  return { sha256: hash(JSON.stringify(files)), bytes: files.reduce((sum, row) => sum + row.size, 0), files };
}

function childToolIdentity(prepared, env) {
  const directory = path.join(env.RUNNER_TEMP, "gate-bin");
  const identity = { commit: prepared.info.rustright_commit };
  for (const [name, key] of [["gate", "engine_sha256"], ["gate-standard", "checker_sha256"], ["probe", "probe_sha256"]]) {
    identity[key] = hashFile(path.join(directory, name));
  }
  assert.match(command(path.join(directory, "gate"), ["version"], { env }), new RegExp(` ${identity.commit}\\s*$`));
  return identity;
}

function readSeed(fixture, env) {
  const seed = path.join(env.RUNNER_TEMP, "live-seed"), prepared = json(path.join(seed, "bootstrap/prepared.json"));
  assert.equal(prepared.schema, "rightkit.gate-live-child-prepared/1");
  assert.equal(prepared.child_run, env.GITHUB_RUN_ID); assert.equal(env.GITHUB_RUN_ATTEMPT, "1");
  assert.equal(prepared.request_id, env.REQUEST_ID); assert.equal(prepared.commit, env.EXPECTED_SHA); assert.equal(prepared.tree, env.EXPECTED_TREE);
  assert.equal(git(fixture, "rev-parse", "HEAD"), prepared.commit);
  assert.equal(git(sourceRoot, "rev-parse", "HEAD"), prepared.info.rightkit_commit);
  verifyLiveFixtureFiles(readCommittedFixture(fixture, prepared.commit), prepared.info);
  const candidate = path.join(env.RUNNER_TEMP, "live-parent-candidate");
  fs.cpSync(path.join(seed, "bootstrap/candidate"), candidate, { recursive: true, errorOnExist: true, force: false });
  validateLiveCandidateFiles(directoryFiles(candidate), prepared.candidate_expected);
  prepared.fixture = path.resolve(fixture); prepared.candidate = candidate;
  prepared.archive = path.join(candidate, "packed/rightkit-release.tgz");
  prepared.generator_archive = path.join(candidate, "packed/rightkit-ci.tgz");
  assert.equal(hashFile(prepared.archive), prepared.archive_sha256); assert.equal(hashFile(prepared.generator_archive), prepared.generator_sha256);
  const bin = path.join(env.RUNNER_TEMP, "gate-bin"); fs.mkdirSync(bin);
  for (const name of ["gate", "gate-standard", "probe"]) {
    fs.copyFileSync(path.join(seed, "bootstrap/bin", name), path.join(bin, name));
    fs.chmodSync(path.join(bin, name), 0o755);
  }
  assert.deepEqual(childToolIdentity(prepared, env), json(path.join(seed, "bootstrap/tools.json")), "fresh runner substituted a qualified Linux executable");
  writeJSON(path.join(env.RUNNER_TEMP, "live-child-prepared.json"), prepared);
  return prepared;
}

export async function initCacheChild(fixture, phase, env = process.env) {
  phaseName(phase);
  assert.equal(process.platform, "linux"); assert.equal(env.GITHUB_ACTIONS, "true");
  assert.equal(env.GITHUB_REPOSITORY, REPOSITORY); assert.equal(env.GITHUB_JOB, "cache-" + phase.toLowerCase());
  assert.ok(!env.GH_TOKEN && !env.GITHUB_TOKEN, "cache initialization needs no API credential");
  const prepared = phase === "A" ? json(path.join(env.RUNNER_TEMP, "live-child-prepared.json")) : readSeed(fixture, env);
  assert.equal(prepared.commit, git(fixture, "rev-parse", "HEAD"));
  assert.equal(prepared.info.rightkit_commit, git(sourceRoot, "rev-parse", "HEAD"));
  validateLiveCandidateFiles(directoryFiles(prepared.candidate), prepared.candidate_expected);
  const tools = childToolIdentity(prepared, env);
  const work = path.join(env.RUNNER_TEMP, "live-child"); fs.mkdirSync(work);
  const pkgRoot = path.join(env.RUNNER_TEMP, "live-unpacked"), generatorRoot = path.join(env.RUNNER_TEMP, "live-generator");
  for (const [archive, target] of [[prepared.archive, pkgRoot], [prepared.generator_archive, generatorRoot]]) {
    fs.mkdirSync(target); command(archiveTool(), ["-xzf", archive, "-C", target], { env });
  }
  const generator = await import(pathToFileURL(path.join(generatorRoot, "package/manifest.mjs")));
  assert.equal(generator.RUSTRIGHT_GATE.commit, prepared.info.rustright_commit);
  const runtime = { ...env, GATE_HOME: path.join(env.RUNNER_TEMP, "gate-home"), RK_GATE: path.join(env.RUNNER_TEMP, "gate-bin/gate") };
  command(process.execPath, ["--input-type=commonjs", "-e", generator.GATE_FLOOR_SCRIPT], { env: runtime });
  command(process.execPath, ["--input-type=commonjs", "-e", generator.GATE_CACHE_PATHS_SCRIPT], { env: runtime });
  const paths = json(path.join(env.RUNNER_TEMP, "gate-cache-paths.json"));
  assert.deepEqual(Object.keys(paths).sort(), [...CACHE_FIELDS].sort());
  const reported = JSON.parse(command(runtime.RK_GATE, ["paths", "--json"], { env: runtime }));
  assert.deepEqual(paths, generator.gateCachePaths(reported));
  const observers = path.join(env.RUNNER_TEMP, "live-observers"); fs.mkdirSync(observers);
  const ledger = path.join(work, "native-tools.jsonl");
  for (const name of ["cargo", "rustc", "rustdoc", "clippy-driver"]) {
    const real = command("rustup", ["which", "--toolchain", "1.100.1", name], { cwd: fixture, env }).trim();
    assert.ok(path.isAbsolute(real));
    const observer = path.join(observers, name);
    fs.copyFileSync(path.join(env.RUNNER_TEMP, "gate-bin/probe"), observer); fs.chmodSync(observer, 0o755);
    writeJSON(observer + ".json", { program: real, ledger });
  }
  const boot = fs.readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
  assert.match(boot, /^[0-9a-f-]{36}$/);
  const state = { phase, fixture: path.resolve(fixture), work, paths, reported, tools, ledger, observers,
    runner_boot_id: boot, job: env.GITHUB_JOB, prepared };
  writeJSON(childStateFile(env), state);
  const previous = phase === "C" ? "B" : "A";
  fs.appendFileSync(env.GITHUB_OUTPUT, `restore_key=${cacheKey(previous, env)}\nsave_key=${cacheKey(phase, env)}\n`);
  console.log("Hosted cache paths from actual packed generator and engine", phase, JSON.stringify(paths));
  return state;
}

function nativeCompileStarted(row) {
  if (!["rustc", "rustdoc", "clippy-driver"].includes(row.label)) return false;
  return !row.args.some((arg) => ["-vV", "-V", "--version"].includes(arg) || arg.startsWith("--print"));
}

function deriveCacheCommit(fixture, phase, env) {
  // B is one actual Rust source edit. Replaying the same commit in C is
  // deterministic; C then changes a declared non-Rust recheck input so the
  // gate must invoke Cargo rather than satisfying this proof with a job hit.
  const file = path.join(fixture, "native/src/main.rs"), original = fs.readFileSync(file, "utf8");
  assert.equal(original.split("rust:live").length, 2);
  fs.writeFileSync(file, original.replace("rust:live", "rust:cache-b"));
  const commit = (message) => {
    command("git", ["add", "native/src/main.rs", "ci/recheck.txt"], { cwd: fixture, env });
    command("git", ["-c", "user.name=Gate cache acceptance", "-c", "user.email=gate-cache@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", message],
      { cwd: fixture, env: { ...env, GIT_AUTHOR_DATE: "2000-01-01T00:00:00Z", GIT_COMMITTER_DATE: "2000-01-01T00:00:00Z" } });
  };
  commit("B: change one actual Rust input");
  const b = git(fixture, "rev-parse", "HEAD");
  if (phase === "C") {
    fs.writeFileSync(path.join(fixture, "ci/recheck.txt"), "C\n");
    commit("C: require compatible Cargo recheck without a Rust source change");
  }
  return { b, commit: git(fixture, "rev-parse", "HEAD"), tree: git(fixture, "rev-parse", "HEAD^{tree}") };
}

export async function runCacheChild(fixture, phase, env = process.env) {
  phaseName(phase);
  assert.ok(!env.GH_TOKEN && !env.GITHUB_TOKEN, "actual cached compilation receives no API credential");
  const state = json(childStateFile(env)), { prepared, work, paths } = state;
  assert.equal(state.phase, phase); assert.equal(state.fixture, path.resolve(fixture));
  assert.deepEqual(childToolIdentity(prepared, env), state.tools);
  const restored = cacheSnapshot(paths), previousDirectory = phase === "C" ? "live-previous" : "live-seed";
  let previous;
  if (phase === "A") {
    assert.equal(env.CACHE_MATCHED_KEY ?? "", ""); assert.notEqual(env.CACHE_HIT, "true");
    assert.equal(restored.bytes, 0, "fresh seed unexpectedly started with compiler/store bytes");
  } else {
    previous = json(path.join(env.RUNNER_TEMP, previousDirectory, "phase.json"));
    assert.equal(previous.phase, phase === "B" ? "A" : "B");
    assert.equal(env.CACHE_HIT, "true"); assert.equal(env.CACHE_MATCHED_KEY, previous.saved_key);
    assert.equal(env.CACHE_MATCHED_KEY, cacheKey(previous.phase, env));
    assert.ok(restored.bytes > 0); assert.equal(restored.sha256, previous.saved_content_sha256);
    assert.deepEqual(restored, json(path.join(env.RUNNER_TEMP, previousDirectory, "cache-snapshot.json")), "restored cache bytes differ from the real saved state");
    assert.deepEqual(paths, previous.engine_paths);
    assert.notEqual(state.runner_boot_id, previous.runner_boot_id, "dependent cache phase reused its runner");
  }
  fs.writeFileSync(path.join(env.RUNNER_TEMP, "gate-home-restored"), "actual restore completed\n");
  const runtime = { ...env, PATH: state.observers + path.delimiter + env.PATH,
    GATE_HOME: path.join(env.RUNNER_TEMP, "gate-home"), RK_GATE: path.join(env.RUNNER_TEMP, "gate-bin/gate"),
    CI_ONLY_CHILD: "1", CI_ONLY_HOLD: "0", CI_ONLY_EVENTS: path.join(work, "events.jsonl") };
  let source = { commit: prepared.commit, tree: prepared.tree }, reply;
  if (phase === "A") {
    await runLiveChild(fixture, runtime);
    reply = json(path.join(work, "compile.json"));
  } else {
    source = deriveCacheCommit(fixture, phase, runtime);
    if (phase === "C") assert.equal(source.b, previous.source_commit, "third runner did not recreate the exact changed source B");
    const pkg = path.join(env.RUNNER_TEMP, "live-unpacked/package"), entry = path.join(pkg, json(path.join(pkg, "package.json")).bin["rightkit-gate"]);
    const raw = command(process.execPath, [entry, "--to", "compile", "--repo", fixture, "--commit", source.commit, "--workspace", "rust", "--json"],
      { cwd: fixture, env: runtime, timeout: 6 * 60_000, evidenceFile: path.join(work, "compile.json") });
    reply = JSON.parse(raw);
    assert.equal(reply.commit, source.commit); assert.equal(reply.tree, source.tree);
    assert.equal(reply.class_a?.status, "pass"); assert.equal(reply.class_a?.counts?.skipped, 0);
    assert.equal(reply.door?.stage, "compile"); assert.equal(reply.door?.exit_code, 0);
    assert.equal(reply.door?.engine_commit, prepared.info.rustright_commit); assert.equal(reply.door?.engine_sha256, state.tools.engine_sha256);
    assert.ok(reply.dispatch == null); assert.equal(reply.jobs.length, 1); assert.equal((reply.go_qa ?? []).length, 0);
    assert.equal(reply.results.length, 1); assert.equal(reply.results[0].workspace, "rust"); assert.equal(reply.results[0].status, "pass");
    assert.ok(reply.results[0].steps.every((step) => ["pass", "cached"].includes(step.status)));
  }
  const events = readEvents(runtime.CI_ONLY_EVENTS), built = events.filter((row) => row.kind === "rust-built");
  assert.equal(built.length, 1, "job cache hit cannot stand in for actual Cargo reuse");
  const units = built[0].units;
  assert.equal(units.length, 2); assert.ok(units.every((unit) => typeof unit.fresh === "boolean" && unit.target.name === "rk_live"));
  const calls = readEvents(state.ledger);
  const cargoCalls = calls.filter((row) => row.label === "cargo" && ["test", "build"].includes(row.args[0])).length;
  const compilerStarts = calls.filter(nativeCompileStarted).length;
  assert.equal(cargoCalls, 2, "real Cargo test-build and product build must both execute");
  const compiled = units.filter((unit) => !unit.fresh).length, fresh = units.length - compiled;
  if (phase === "C") {
    assert.equal(compiled, 0); assert.equal(fresh, 2); assert.equal(compilerStarts, 0, "restored compatible units restarted a real compiler");
  } else {
    assert.equal(compiled, 2); assert.equal(fresh, 0); assert.ok(compilerStarts > 0, "Cargo's cold/changed output has no independent compiler-start witness");
  }
  const rust = reply.results.find((row) => row.workspace === "rust"), product = path.join(rust.target, "release/rk_live");
  const output = command(product, [], { cwd: fixture, env: runtime }).trim();
  assert.equal(output, phase === "A" ? "rust:live" : "rust:cache-b");
  const snapshot = cacheSnapshot(paths); assert.ok(snapshot.bytes > 0);
  writeJSON(path.join(work, "cache-snapshot.json"), snapshot);
  const generator = await import(pathToFileURL(path.join(env.RUNNER_TEMP, "live-generator/package/manifest.mjs")));
  const changed = generator.gateCacheChanged(paths, path.join(env.RUNNER_TEMP, "gate-home-restored"));
  if (phase !== "C") assert.equal(changed, true, "actual changed compiler work was not eligible to advance the hosted cache");
  fs.appendFileSync(env.GITHUB_OUTPUT, `changed=${changed}\n`);
  const draft = { phase, job: state.job, runner_boot_id: state.runner_boot_id,
    source_commit: source.commit, source_tree: source.tree, rust_input_sha256: hashFile(path.join(fixture, "native/src/main.rs")),
    engine_paths: paths, restored_key: phase === "A" ? null : env.CACHE_MATCHED_KEY,
    restored_bytes: restored.bytes, restored_content_sha256: phase === "A" ? null : restored.sha256,
    saved_key: phase === "C" ? null : cacheKey(phase, env), saved_cache_id: null, saved_archive_bytes: null,
    saved_content_sha256: phase === "C" ? null : snapshot.sha256,
    gate_jobs: reply.jobs.length, cargo_calls: cargoCalls, compiled_units: compiled, fresh_units: fresh,
    compiler_starts: compilerStarts, output_sha256: hashFile(product), output };
  if (previous) {
    if (phase === "B") { assert.notEqual(draft.rust_input_sha256, previous.rust_input_sha256); assert.notEqual(draft.output_sha256, previous.output_sha256); }
    else { assert.equal(draft.rust_input_sha256, previous.rust_input_sha256); assert.equal(draft.output_sha256, previous.output_sha256); }
  }
  writeJSON(path.join(work, "phase-draft.json"), draft);
  writeJSON(path.join(work, "tool-identities.json"), state.tools);
  if (phase === "A") {
    const bootstrap = path.join(work, "bootstrap"); fs.mkdirSync(bootstrap);
    fs.cpSync(prepared.candidate, path.join(bootstrap, "candidate"), { recursive: true });
    fs.mkdirSync(path.join(bootstrap, "bin"));
    for (const name of ["gate", "gate-standard", "probe"]) fs.copyFileSync(path.join(env.RUNNER_TEMP, "gate-bin", name), path.join(bootstrap, "bin", name));
    writeJSON(path.join(bootstrap, "prepared.json"), prepared); writeJSON(path.join(bootstrap, "tools.json"), state.tools);
    fs.renameSync(path.join(work, "report.json"), path.join(work, "base-report.json"));
  }
  console.log("Actual hosted cache workload", phase, JSON.stringify(draft));
  return draft;
}

export async function sealCacheChild(fixture, phase, env = process.env) {
  phaseName(phase);
  const state = json(childStateFile(env)), { prepared, work } = state;
  assert.equal(state.phase, phase); assert.equal(path.resolve(fixture), state.fixture);
  const draft = json(path.join(work, "phase-draft.json"));
  const jobs = list(`repos/${REPOSITORY}/actions/runs/${env.GITHUB_RUN_ID}/attempts/1/jobs?per_page=100`, "jobs", env)
    .filter((job) => job.name === state.job);
  assert.equal(jobs.length, 1); assert.equal(jobs[0].status, "in_progress");
  draft.job_id = String(jobs[0].id); assert.match(draft.job_id, decimal);
  assert.equal(jobs[0].runner_name, env.RUNNER_NAME);
  if (phase !== "C") {
    let entries = [];
    for (const until = Date.now() + 45_000; entries.length === 0;) {
      entries = list(`repos/${REPOSITORY}/actions/caches?key=${encodeURIComponent(draft.saved_key)}&ref=${encodeURIComponent(env.GITHUB_REF)}&per_page=100`, "actions_caches", env)
        .filter((entry) => entry.key === draft.saved_key && entry.ref === env.GITHUB_REF);
      if (entries.length === 0) { assert.ok(Date.now() < until, "actions/cache/save produced no actual hosted entry"); await pause(1000); }
    }
    assert.equal(entries.length, 1); assert.ok(Number.isSafeInteger(entries[0].size_in_bytes) && entries[0].size_in_bytes > 0);
    draft.saved_cache_id = String(entries[0].id); assert.match(draft.saved_cache_id, decimal);
    draft.saved_archive_bytes = entries[0].size_in_bytes;
  }
  writeJSON(path.join(work, "phase.json"), draft);
  if (phase === "C") {
    const seed = path.join(env.RUNNER_TEMP, "live-seed"), prior = path.join(env.RUNNER_TEMP, "live-previous");
    const phases = [json(path.join(seed, "phase.json")), json(path.join(prior, "phase.json")), draft];
    assert.deepEqual(phases.map((row) => row.phase), ["A", "B", "C"]);
    assert.equal(new Set(phases.map((row) => row.job_id)).size, 3); assert.equal(new Set(phases.map((row) => row.runner_boot_id)).size, 3);
    assert.deepEqual(json(path.join(seed, "tool-identities.json")), state.tools);
    assert.deepEqual(json(path.join(prior, "tool-identities.json")), state.tools);
    const report = json(path.join(seed, "base-report.json"));
    assert.equal(report.commit, prepared.commit); assert.equal(report.tree, prepared.tree); assert.equal(report.request_id, prepared.request_id);
    assert.equal(report.engine.sha256, state.tools.engine_sha256); assert.equal(report.engine.checker_sha256, state.tools.checker_sha256);
    report.cache = { schema: "rightkit.gate-hosted-cache/1", status: "pass", scope: "rust", path_source: "packed-generator/engine-paths",
      go_benefit_measured: false, engine_sha256: state.tools.engine_sha256, checker_sha256: state.tools.checker_sha256,
      probe_sha256: state.tools.probe_sha256, phases };
    validateHostedCacheProof(report.cache, report);
    writeJSON(path.join(work, "report.json"), report);
    console.log("Three fresh hosted runners restored A, advanced B and reused B through actual Cargo", env.GITHUB_RUN_ID);
    return report;
  }
  return draft;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [mode, ...args] = process.argv.slice(2);
  if (mode === "selfcheck") selfcheck();
  else if (mode === "materialize") {
    assert.equal(args.length, 4, "materialize <new-directory> <rightkit-sha> <rustright-sha> <immutable-ref>");
    const [destination, rightkit_commit, rustright_commit, ref] = args;
    console.log("Materialized", materializeLiveFixture(destination, { schema: "rightkit.gate-live-ci-fixture/1",
      repository: REPOSITORY, rightkit_commit, rustright_commit, ref }), "exact fixture files");
  } else if (mode === "verify-fixture") {
    assert.equal(args.length, 2, "verify-fixture <fixture-sha> <engine-sha>");
    const checked = await verifyLiveFixtureRevision(args[0], args[1]);
    console.log(JSON.stringify({ verified: true, commit: checked.commit, tree: checked.tree, ref: checked.info.ref,
      rightkit_commit: checked.info.rightkit_commit, rustright_commit: checked.info.rustright_commit }));
  } else if (mode === "child-prepare") await prepareLiveChild(path.resolve(args[0]));
  else if (mode === "child-run") await runLiveChild(path.resolve(args[0]));
  else if (mode === "child-cache-init") await initCacheChild(path.resolve(args[0]), args[1]);
  else if (mode === "child-cache-run") await runCacheChild(path.resolve(args[0]), args[1]);
  else if (mode === "child-cache-seal") await sealCacheChild(path.resolve(args[0]), args[1]);
  else throw new Error("expected selfcheck, materialize, verify-fixture, child-prepare, child-run or child-cache-init/run/seal");
}

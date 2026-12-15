// SSOT L186, L188, L200, L204. The only build entry is the CLI in the actual
// package. This small app has no registry dependencies. The changed lock
// belongs to a member, and the failing test changes no compiler input.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { toolchainJourney } from "./gate-toolchain-journey.mjs";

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

function dependencyTreeHash(root) {
  const digest = createHash("sha256");
  const walk = (relative) => {
    for (const entry of fs.readdirSync(path.join(root, relative), { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name, "en"))) {
      const name = relative ? `${relative}/${entry.name}` : entry.name;
      assert.ok(entry.isFile() || entry.isDirectory(), "locked parser contains a nonregular entry");
      if (entry.isDirectory()) walk(name);
      else {
        const bytes = fs.readFileSync(path.join(root, name));
        digest.update(`${name}\0${bytes.length}\0`); digest.update(bytes);
      }
    }
  };
  walk("");
  return digest.digest("hex");
}

// The raw archive has no dependency installation. Copy only the real parser
// dependency from this consumer's already-frozen source installation, verify
// its entire file tree, and require normal package-local Node resolution. The
// subsequent driver has no source-checkout fallback or substitute loader.
function isolatedPackedGenerator(pkg, env) {
  const sourceRepo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
  const requireSource = createRequire(path.join(sourceRepo, "packages/release/package.json"));
  let source = path.dirname(fs.realpathSync(requireSource.resolve("smol-toml")));
  while (!fs.existsSync(path.join(source, "package.json"))) {
    const parent = path.dirname(source); assert.notEqual(parent, source, "parser package root was not found"); source = parent;
  }
  const within = path.relative(fs.realpathSync(sourceRepo), source);
  assert.ok(within && !within.startsWith("..") && !path.isAbsolute(within), "parser did not come from the frozen checkout installation");
  const expected = JSON.parse(fs.readFileSync(path.join(pkg, "package.json"))).dependencies["smol-toml"];
  const manifest = JSON.parse(fs.readFileSync(path.join(source, "package.json")));
  assert.match(expected, /^\d+\.\d+\.\d+$/); assert.equal(manifest.name, "smol-toml"); assert.equal(manifest.version, expected);
  const sourceHash = dependencyTreeHash(source), target = path.join(pkg, "node_modules", "smol-toml");
  if (!fs.existsSync(target)) fs.cpSync(source, target, { recursive: true, dereference: true, errorOnExist: true, force: false });
  const copiedHash = dependencyTreeHash(target);
  assert.equal(copiedHash, sourceHash, "isolated parser differs from the exact locked dependency");
  const cleanEnv = Object.fromEntries(Object.entries(env).filter(([name]) => !["NODE_PATH", "NODE_OPTIONS", "RK_RELEASE_PACKAGE_ROOT"].includes(name.toUpperCase())));
  cleanEnv.RK_RELEASE_PACKAGE_ROOT = pkg;
  const driver = path.join(env.RUNNER_TEMP, "packed-plan-driver.mjs");
  fs.writeFileSync(driver, [
    'import assert from "node:assert/strict";',
    'import fs from "node:fs";',
    'import path from "node:path";',
    'import { createHash } from "node:crypto";',
    'import { createRequire } from "node:module";',
    'import { pathToFileURL } from "node:url";',
    'const [pkg, repo, expected] = process.argv.slice(2);',
    'const resolved = fs.realpathSync(createRequire(path.join(pkg, "package.json")).resolve("smol-toml"));',
    'const relative = path.relative(fs.realpathSync(pkg), resolved);',
    'assert.ok(relative && !relative.startsWith("..") && !path.isAbsolute(relative), "parser escaped the isolated package");',
    'assert.equal(JSON.parse(fs.readFileSync(path.join(pkg, "node_modules/smol-toml/package.json"))).version, expected);',
    'const { discoverRepo, renderGateJson } = await import(pathToFileURL(path.join(pkg, "app-sync.mjs")));',
    'const first = renderGateJson(discoverRepo(repo));',
    'assert.deepEqual(first.problems, []); assert.deepEqual(first.closureWarnings, []);',
    'fs.writeFileSync(path.join(repo, "gate.json"), first.text);',
    'const second = renderGateJson(discoverRepo(repo));',
    'assert.deepEqual(second.problems, []); assert.deepEqual(second.closureWarnings, []); assert.equal(second.text, first.text, "generated plan changed on its repeat");',
    'process.stdout.write(JSON.stringify({ plan_sha256: createHash("sha256").update(first.text).digest("hex"), resolved_relative: relative.split(path.sep).join("/"), stable: true }));',
    '',
  ].join("\n"));
  return { env: cleanEnv, driver, parser: { name: "smol-toml", version: expected, source_tree_sha256: sourceHash, isolated_tree_sha256: copiedHash } };
}

export async function nativeJourney({ pkg, env, run, engine, probe }) {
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
  const result = (before, sha, expectedWorkspace = workspace) => {
    const created = jobs().filter((id) => !before.includes(id));
    assert.equal(created.length, 1, "expected exactly one new native job");
    const job = JSON.parse(fs.readFileSync(path.join(jobsDir, created[0], "result.json")));
    assert.equal(job.commit, sha);
    assert.equal(job.gate_commit, engine);
    assert.equal(job.workspace, expectedWorkspace);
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

  // B02: use the shipped generator itself, then execute its exact output in
  // this same app. The manual plan above has already proved the independent
  // stale-lock and failed-required-test controls and is no longer needed.
  const isolated = isolatedPackedGenerator(pkg, env);
  write("mode.txt", "pass");
  write("web/input.txt", "generated frontend\n");
  write("web/build.mjs", [
    'import assert from "node:assert/strict";',
    'import fs from "node:fs";',
    'import path from "node:path";',
    'assert.ok(process.env.GATE_TARGET_DIR, "missing admitted target");',
    'const out = path.join(process.env.GATE_TARGET_DIR, "web", "asset.txt");',
    'fs.mkdirSync(path.dirname(out), { recursive: true });',
    'fs.writeFileSync(out, fs.readFileSync("web/input.txt"));',
    'console.log("generated-node-build=" + fs.readFileSync(out, "utf8").trim());',
    '',
  ].join("\n"));
  write("web/asset.test.mjs", [
    'import test from "node:test";',
    'import assert from "node:assert/strict";',
    'import fs from "node:fs";',
    'import path from "node:path";',
    'test("the generated plan produces the committed frontend", () => {',
    '  const actual = fs.readFileSync(path.join(process.env.GATE_TARGET_DIR, "web", "asset.txt"), "utf8");',
    '  assert.equal(actual, fs.readFileSync("web/input.txt", "utf8"));',
    '  console.log("generated-node-observation=" + actual.trim());',
    '});',
    '',
  ].join("\n"));
  write("qa/go.mod", "module example.invalid/generated-consumer\n\ngo 1.21\n");
  write("qa/products_test.go", [
    'package consumer',
    'import ("os"; "os/exec"; "path/filepath"; "runtime"; "strings"; "testing")',
    'func TestGeneratedProducts(t *testing.T) {',
    '  suffix := ""; if runtime.GOOS == "windows" { suffix = ".exe" }',
    '  rust, err := exec.Command(filepath.Join(".gate-inputs", "root", "release", "rk_native" + suffix)).Output(); if err != nil { t.Fatal(err) }',
    '  if strings.TrimSpace(string(rust)) != "member 0.2.0" { t.Fatalf("wrong Rust product: %q", rust) }',
    '  frontend, err := os.ReadFile(filepath.Join(".gate-inputs", "frontend", "web", "asset.txt")); if err != nil { t.Fatal(err) }',
    '  want, err := os.ReadFile(filepath.Join("..", "web", "input.txt")); if err != nil { t.Fatal(err) }',
    '  if string(frontend) != string(want) { t.Fatalf("wrong frontend product: %q", frontend) }',
    '  t.Logf("generated-go-consumer=%s|%s", strings.TrimSpace(string(rust)), strings.TrimSpace(string(frontend)))',
    '}',
    '',
  ].join("\n"));
  const goVersion = execFileSync("go", ["env", "GOVERSION"], {
    cwd: repo, env: { ...isolated.env, GOTOOLCHAIN: "local", GOWORK: "off", GOENV: "off", GOFLAGS: "" }, encoding: "utf8", windowsHide: true,
  }).trim();
  assert.match(goVersion, /^go1\.\d+\.\d+$/);
  // These are app-owned declarations supplied to the real generator. It must
  // retain their capabilities, inputs and outputs while generating Cargo work;
  // no generated command is replaced after the output is written.
  write("gate.json", JSON.stringify({
    checks: [
      { id: "standard", standard: true },
      { id: "frontend-build-syntax", kind: "node", dir: ".", cmd: "node --check web/build.mjs", reads: ["web/build.mjs"] },
      { id: "frontend-test-syntax", kind: "node", dir: ".", cmd: "node --check web/asset.test.mjs", reads: ["web/asset.test.mjs"] },
    ],
    workspaces: [
      { id: "root", kind: "cargo", dir: ".", reads: [...reads, "mode.txt"],
        b: ["cargo clippy --workspace --all-targets --locked --release -- -D warnings"],
        build: [{ cmd: "cargo build --workspace --locked --release", outputs: ["release/rk_native{exe}"] }] },
      { id: "frontend", kind: "node", dir: ".", reads: ["web"],
        build: [{ cmd: "node web/build.mjs", outputs: ["web/asset.txt"] }], tests: ["node --test web/asset.test.mjs"] },
      { id: "qa", kind: "go", dir: "qa", toolchain: goVersion, reads: ["qa", "web/input.txt"],
        inputs: [{ workspace: "root", output: "release/rk_native{exe}" }, { workspace: "frontend", output: "web/asset.txt" }],
        tests: ["go test -count=1 -v ."] },
    ],
  }, null, 2) + "\n");
  execFileSync("cargo", ["fmt", "--all"], { cwd: repo, env: isolated.env, stdio: "inherit" });
  commit("Declare app-owned mixed workloads and product inputs before sync");
  const generatedData = JSON.parse(execFileSync(process.execPath, [isolated.driver, pkg, repo, isolated.parser.version], { cwd: repo, env: isolated.env, encoding: "utf8", windowsHide: true }));
  const generatedPlan = JSON.parse(fs.readFileSync(path.join(repo, "gate.json")));
  assert.deepEqual(generatedPlan.workspaces.map((row) => [row.id, row.kind]), [["root", "cargo"], ["frontend", "node"], ["qa", "go"]]);
  assert.equal(hash(path.join(repo, "gate.json")), generatedData.plan_sha256);
  const generatedCommit = commit("Use the exact stable packed generator plan");
  const beforeGenerated = jobs();
  const generatedPreflight = run(["--to", "preflight"], 0, /--to preflight: pass/, repo, generatedCommit, isolated.env);
  assert.deepEqual(jobs(), beforeGenerated, "generated preflight admitted compilation");
  assert.equal((generatedPreflight.go_qa ?? []).length, 0, "generated preflight ran Go QA");
  const compiled = run(["--to", "compile"], 0, /--to compile: pass/, repo, generatedCommit, isolated.env);
  const generatedJobs = jobs().filter((id) => !beforeGenerated.includes(id)).map((id) => JSON.parse(fs.readFileSync(path.join(jobsDir, id, "result.json"))));
  assert.deepEqual(generatedJobs.map((job) => job.workspace).sort(), ["frontend", "root"]);
  for (const job of generatedJobs) {
    assert.equal(job.commit, generatedCommit); assert.equal(job.gate_commit, engine); assert.equal(job.status, "pass");
    assert.equal(job.steps.find((step) => step.name === "build:1").status, "pass");
    assert.equal(testStep(job).status, "pass", "the generated required tests did not run");
  }
  const generatedRust = generatedJobs.find((job) => job.workspace === "root"), generatedNode = generatedJobs.find((job) => job.workspace === "frontend");
  assert.match(fs.readFileSync(testStep(generatedRust).log, "utf8"), /required_test.*ok/);
  assert.match(fs.readFileSync(testStep(generatedNode).log, "utf8"), /generated-node-observation=generated frontend/);
  assert.equal(compiled.go_qa.length, 1); assert.equal(compiled.go_qa[0].workspace, "qa");
  assert.equal(compiled.go_qa[0].name, "test:1"); assert.equal(compiled.go_qa[0].status, "pass");
  assert.match(fs.readFileSync(compiled.go_qa[0].log, "utf8"), /generated-go-consumer=member 0\.2\.0\|generated frontend/);
  const generatedProduct = (id, rel) => {
    const answer = readGateStored({ repo, env: isolated.env, commit: generatedCommit, workspace: id, to: "compile" });
    assert.ok(answer.ok, answer.problems.join("\n")); assert.equal(answer.entries.length, 1);
    const [stored] = answer.entries; assert.equal(stored.step, "build:1"); assert.equal(stored.rel, rel);
    assert.equal(hash(path.join(stored.folder, stored.rel)), stored.digest); return stored.digest;
  };
  const products = {
    rust_sha256: generatedProduct("root", "release/rk_native" + (process.platform === "win32" ? ".exe" : "")),
    frontend_sha256: generatedProduct("frontend", "web/asset.txt"),
  };
  const afterGenerated = jobs(), validManifest = fs.readFileSync(path.join(repo, "Cargo.toml"), "utf8");
  assert.match(validManifest, /strip = "symbols"/);
  write("Cargo.toml", validManifest.replace('strip = "symbols"', 'strip = "none"'));
  const generatedBad = commit("Break the generated plan's required standard field");
  run(["--to", "compile"], 1, /standard|P1/, repo, generatedBad, isolated.env);
  assert.deepEqual(jobs(), afterGenerated, "broken generated standard reached a native job");
  write("Cargo.toml", validManifest);
  const generatedRepair = commit("Repair the standard field without changing the generated plan");
  const repaired = run(["--to", "compile"], 0, /--to compile: pass/, repo, generatedRepair, isolated.env);
  assert.deepEqual(jobs(), afterGenerated, "repair of identical generated inputs repeated compilation");
  assert.equal(repaired.go_qa.length, 1); assert.equal(repaired.go_qa[0].status, "pass", "fresh Go QA after repair did not pass");
  const generated = { plan_sha256: generatedData.plan_sha256, generator_sha256: hash(path.join(pkg, "app-sync.mjs")),
    first_commit: generatedCommit, bad_commit: generatedBad, repaired_commit: generatedRepair,
    stable: true, preflight: "pass", compile: "pass", refusal: "standard", repair: "pass", warm_reused: true, workspace: "root",
    workspaces: ["root", "frontend", "qa"], outcomes: { rust_build: "pass", rust_test: "pass", node_build: "pass", node_test: "pass", go_test: "pass" },
    counts: { jobs: generatedJobs.length, go_qa: compiled.go_qa.length, repair_go_qa: repaired.go_qa.length }, products,
    parser: { ...isolated.parser, resolved_relative: generatedData.resolved_relative } };
  // B04: the previous native parser is reconstructed from qualified source.
  // Its binary and isolated floor stay unchanged. Reuse this fixture's exact
  // generated configuration, then restore the candidate revision. This is
  // parser compatibility evidence, not execution of an installer promotion.
  const previousEngine = "2b4e86a265c54dad2fd7fe819e507c246917efff";
  assert.equal(env.PREVIOUS_ENGINE, previousEngine);
  assert.ok(path.isAbsolute(env.PREVIOUS_GATE), "the reconstructed previous native gate is required");
  const previous = env.PREVIOUS_GATE;
  const version = execFileSync(previous, ["version"], { env, encoding: "utf8", windowsHide: true, timeout: 30_000 }).trim();
  assert.match(version, new RegExp(`^simple-gate \\d+\\.\\d+\\.\\d+ ${previousEngine}$`));
  const oldRoot = fs.mkdtempSync(path.join(env.RUNNER_TEMP, "native-old-parser-"));
  const oldHome = path.join(oldRoot, "home");
  fs.mkdirSync(oldHome);
  fs.copyFileSync(path.join(env.GATE_HOME, "floor.json"), path.join(oldHome, "floor.json"));
  const retainedOldState = () => ({ gate_sha256: hash(previous), floor_sha256: hash(path.join(oldHome, "floor.json")) });
  const oldState = () => ({ ...retainedOldState(), config_sha256: hash(path.join(repo, "gate.json")) });
  const retainedBefore = retainedOldState(), candidateRevision = git("rev-parse", "HEAD");
  let oldBefore;
  try {
    git("checkout", "--detach", generatedCommit);
    oldBefore = oldState();
    assert.equal(oldBefore.config_sha256, generatedData.plan_sha256);
    const oldResult = spawnSync(previous, ["ci", repo, "--to", "check", "--commit", generatedCommit, "--json"],
      { cwd: repo, env: { ...isolated.env, GATE_HOME: oldHome }, encoding: "utf8", windowsHide: true, timeout: 30_000 });
    fs.writeFileSync(path.join(env.RUNNER_TEMP, "gate-proof", "old-parser.json"), JSON.stringify({ source: previousEngine, version,
      commit: generatedCommit, status: oldResult.status, signal: oldResult.signal, stdout: oldResult.stdout, stderr: oldResult.stderr,
      before: oldBefore, after: oldState() }, null, 2) + "\n");
    if (oldResult.error) throw oldResult.error;
    assert.equal(oldResult.status, 2, oldResult.stderr);
    const oldReply = JSON.parse(oldResult.stdout);
    assert.equal(oldReply.status, "bad-config");
    assert.ok(oldReply.problems.includes('workspaces[1]: \'kind\' is "cargo" or "go"'), "the old real parser did not specifically reject the Node workspace capability");
    assert.equal((oldReply.jobs ?? []).length, 0);
    assert.deepEqual(oldState(), oldBefore);
    assert.equal(git("status", "--porcelain"), "");
  } finally {
    git("checkout", "--detach", candidateRevision);
  }
  assert.equal(git("rev-parse", "HEAD"), candidateRevision);
  assert.deepEqual(oldState(), oldBefore);
  const validPlanText = fs.readFileSync(path.join(repo, "gate.json"), "utf8");
  const badPlan = JSON.parse(validPlanText);
  badPlan.workspaces.find((row) => row.id === "frontend").kind = "invalid";
  write("gate.json", JSON.stringify(badPlan, null, 2) + "\n");
  const badCandidate = commit("Reject malformed capability with the candidate parser");
  const badReply = run(["--to", "compile"], 2, /bad-config/, repo, badCandidate, isolated.env);
  assert.equal(badReply.status, "bad-config");
  assert.ok(badReply.problems.some((problem) => /workspaces\[1\].*kind/.test(problem)));
  assert.deepEqual(jobs(), afterGenerated, "malformed candidate configuration admitted native work");
  write("gate.json", validPlanText);
  const repairedCandidate = commit("Repair the exact generated capability plan");
  const repairedPreflight = run(["--to", "preflight"], 0, /--to preflight: pass/, repo, repairedCandidate, isolated.env);
  assert.equal((repairedPreflight.jobs ?? []).length, 0); assert.equal((repairedPreflight.go_qa ?? []).length, 0);
  assert.deepEqual(jobs(), afterGenerated); assert.deepEqual(oldState(), oldBefore);
  const upgrade = { previous_engine: previousEngine, previous_gate_sha256: oldBefore.gate_sha256,
    previous_source: "reconstructed-qualified-source", qualified_run: "49186389374", candidate_engine: engine,
    valid_commit: generatedCommit, old_exit: 2, old_refusal: "unsupported-node-kind", candidate_valid: "pass",
    bad_commit: badCandidate, bad_exit: 2, bad_refusal: "bad-config", repaired_commit: repairedCandidate, candidate_repair: "pass",
    old_state_before: oldBefore, old_state_after: oldState(), promotion_executed: false };
  const toolchain = await toolchainJourney({ pkg, env: isolated.env, run, repo, write, commit, engine, probe });
  // C05 intentionally selects a different plan in this same fixture. Only
  // the actual retained old binary and floor remain preservation assertions.
  assert.deepEqual(retainedOldState(), retainedBefore, "toolchain recovery changed the retained old binary or floor");
  console.log("Native controls passed", process.platform, valid, entry.digest);
  return { initial, stale, valid, failed, executable: entry.digest, substituted, generated, upgrade, toolchain };
}

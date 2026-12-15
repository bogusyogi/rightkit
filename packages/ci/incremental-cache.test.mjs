// The gate reports account-wide compiler data and private per-home final/cache
// paths. The rendered workflow must restore both and save only after a green
// default-branch tip dispatch changed compiler data. These are source/renderer
// tests; the live D06 witness proves real actions/cache reuse on fresh runners.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { Script } from "node:vm";
import { GATE_CACHE_CHANGED_SCRIPT, GATE_CACHE_PATHS_SCRIPT, GATE_ON_RUNNER_STEP_NAME, RUSTRIGHT_GATE, gateCachePaths, validateManifest } from "./manifest.mjs";
import { renderLanes } from "./sync.mjs";

const base = {
  schemaVersion: 1,
  compile: "github-actions-only",
  profile: "rust-hybrid",
  lanes: ["ci"],
  matrix: { os: ["macos-15", "windows-2025"], node: ["26.15.0"] },
  packageManager: "pnpm@12.29.0",
  templateVersion: "1.0.0",
  gate: { path: "tools/gate" },
  rustCache: { workspaces: ["engine", "."] },
};
const MODES = { plain: base, incremental: { ...base, ciIncremental: true } };

function render(manifest, lane = "ci") {
  assert.deepEqual(validateManifest(manifest).errors, []);
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-inc-"));
  try {
    writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
    return renderLanes(manifest, dir).find((file) => file.lane === lane).content;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
const renderCi = (manifest) => render(manifest, "ci");

const step = (content, name) => {
  const at = content.indexOf(`      - name: ${name}`);
  assert.ok(at >= 0, `step "${name}" is rendered`);
  const next = content.indexOf("\n      - ", at + 1);
  return content.slice(at, next < 0 ? undefined : next);
};
const GATE = RUSTRIGHT_GATE.commit;
const CACHE_FIELDS = ["cache_dir", "artifacts_dir", "builds_dir", "build_dir", "local_identities_file", "unit_use_dir"];
const CACHE_PATHS = CACHE_FIELDS.map((name) => `\${{ steps.gate-paths.outputs.${name} }}`);
const TIP = "github.ref_name == github.event.repository.default_branch && inputs.expected_sha == github.sha";

for (const [mode, manifest] of Object.entries(MODES)) {
  test(`${mode}: the ci job restores reported shared and private data without live state or checkout targets`, () => {
    const content = renderCi(manifest);
    assert.ok(!content.includes("Swatinem/rust-cache"), "no rust-cache step: the gate does not build in the checkout's target");
    const restore = step(content, "Restore the gate's home of the newest default-branch run");
    const save = step(content, "Save the gate's home for the next run");
    for (const s of [restore, save]) {
      for (const p of [...CACHE_PATHS, "~/.cargo/registry/index/", "~/.cargo/registry/cache/", "~/.cargo/git/db/"]) assert.ok(s.includes(`\n            ${p}\n`), `caches ${p}`);
      assert.doesNotMatch(s, /outputs\.(?:home|shared_root|compile_lane_lock|shared_retention_lock|shared_usage_dir)|floor\.json|gate-home\/cargo-build|state\/local-identities/, "only reported reusable data travels, never a floor, root or live state");
      for (const key of ["build_dir", "builds_dir"]) for (const name of [".cargo-lock", ".cargo-build-lock"]) assert.ok(s.includes(`\n            !\${{ steps.gate-paths.outputs.${key} }}/**/${name}\n`), "transient Cargo lock sentinels are excluded");
      assert.ok(!/\n {12}(?:\S+\/)?target\n/.test(s), "no target folder of the checkout");
    }
    const key = /\n          key: (.+)/.exec(save)?.[1];
    assert.equal(key, `fixture-gate-\${{ runner.os }}-${GATE}-\${{ steps.rust-toolchain-id.outputs.id }}-\${{ github.run_id }}-\${{ github.run_attempt }}`, "keyed by OS, gate commit and toolchain; a new key per run");
    assert.ok(restore.includes(`key: ${key}`), "restore and save name the same key");
    const prefix = key.replace("-${{ github.run_id }}-${{ github.run_attempt }}", "");
    assert.ok(restore.endsWith(`          restore-keys: |\n            ${prefix}-`), "falls back to the newest entry of the same OS, gate and toolchain, and to nothing else");
    assert.ok(!/\n {8}if: /.test(restore), "not behind the Rust change detection: an empty home makes the gate build everything");
    const ciJob = content.slice(content.indexOf("\n  ci:\n"), content.indexOf("\n  gate-home-prune:\n"));
    const discovery = step(ciJob, "Read reusable cache paths from the pinned gate");
    assert.ok(discovery.includes(GATE_CACHE_PATHS_SCRIPT.split("\n").map((line) => "          " + line).join("\n")));
    assert.ok(discovery.includes('["paths", "--json"]'), "query the engine, never a guessed OS path");
    assert.ok(ciJob.indexOf(GATE_ON_RUNNER_STEP_NAME) < ciJob.indexOf("Read reusable cache paths") && ciJob.indexOf("Read reusable cache paths") < ciJob.indexOf("Restore the gate's home"));
    assert.equal(ciJob.split(`      - name: ${GATE_ON_RUNNER_STEP_NAME}\n`).length - 1, 1, "bootstrap once despite the earlier cache discovery");
    // A25/A26: Legion's rust-toolchain.toml is engine/'s; rustc at the root would name another toolchain than the one that compiles.
    const id = step(content, "Name the Rust toolchain for the gate home's cache key");
    assert.ok(id.includes("WORKSPACES: engine .") && id.includes('(cd "$w" && rustc -Vv)'), "each workspace's own rustc names the key");
    assert.ok(content.indexOf("id: rust-toolchain-id") < content.indexOf("Restore the gate's home"), "the toolchain id comes first");
    assert.ok(content.indexOf("Restore the gate's home") < content.indexOf("--to compile"), "restored before the door");
    assert.ok(content.indexOf("Save the gate's home") > content.indexOf("--to compile"), "saved after the door");
    assert.ok(!/sccache|RUSTC_WRAPPER|rustc-wrapper|RUSTC_WORKSPACE_WRAPPER/i.test(content), "W1: the gate's stand-in is the only compiler wrapper");
    assert.ok(!content.includes("CARGO_INCREMENTAL"), "the gate gives a step no variable its gate.json does not declare");
  });

  test(`${mode}: the gate's home is saved only by a green dispatch of the default branch's own tip that compiled something`, () => {
    const content = renderCi(manifest);
    const changed = step(content, "Did the gate compile anything this run");
    assert.ok(changed.includes(`\n        if: \${{ success() && ${TIP} }}\n`), "success(), the default branch, its own tip");
    assert.ok(!/always\(\)|failure\(\)|cancelled\(\)|github\.event_name == 'push'|pull_request/.test(changed), "no route from a failed or stopped job, a push or a pull request");
    assert.ok(changed.includes(GATE_CACHE_CHANGED_SCRIPT.split("\n").map((line) => "          " + line).join("\n")));
    assert.ok(changed.includes("paths.build_dir") && changed.includes("paths.builds_dir") && changed.includes('entry.name, "out"'));
    assert.doesNotMatch(changed, /gate-home\/cargo-build|cd "\$GATE_HOME"|builds\/\*\/target/, "the decision reads the reported roots");
    const save = step(content, "Save the gate's home for the next run");
    assert.ok(save.includes("\n        if: ${{ success() && steps.gate-home-changed.outputs.changed == 'true' }}\n"), "an unchanged home is not saved again, and never from a failed job");
    assert.ok(!/always\(\)|failure\(\)|cancelled\(\)/.test(save));
    assert.equal(content.split("actions/cache/save@").length - 1, 2, "two saves in the workflow: the gate's home and the last-green marker");
    // 7573345560 point 1: the ci job builds the dispatched commit's code, so it keeps contents: read; the prune is its own job.
    const ciJob = content.slice(content.indexOf("\n  ci:\n"), content.indexOf("\n  gate-home-prune:\n"));
    assert.ok(!ciJob.includes("actions: write") && !ciJob.includes("gh cache delete"), "the ci job cannot delete caches");
    const pruneJob = content.slice(content.indexOf("\n  gate-home-prune:\n"));
    assert.ok(pruneJob.includes("    needs: [ci]\n"));
    assert.ok(pruneJob.includes(`\n    if: \${{ needs.ci.result == 'success' && ${TIP} }}\n`), "default-branch tip dispatches only, after every ci leg succeeded");
    assert.ok(pruneJob.includes("    permissions:\n      actions: write\n    steps:"), "only actions: write, no contents");
    assert.ok(!pruneJob.includes("actions/checkout") && !/\b(pnpm|npm|cargo|node) /.test(pruneJob), "checks out and runs no repository code");
    assert.ok(pruneJob.includes("PREFIX: fixture-gate-\n") && pruneJob.includes("--sort created_at --order desc") && pruneJob.includes("cut -d- -f1-3"), "keeps the newest entry of each OS, gate commit and toolchain");
    assert.ok(!content.includes("rust-cache-prune") && !content.includes("fixture-rust-"), "the entries of the checkout's target are gone");
  });
}

test("D05: reported paths select both cache scopes and refuse roots, live state, overlap and malformed paths", () => {
  assert.doesNotThrow(() => new Script(GATE_CACHE_PATHS_SCRIPT), "the rendered query is valid CommonJS");
  const reported = (api, root) => ({ home: api.join(root, "private home"), shared_root: api.join(root, "account data"),
    cache_dir: api.join(root, "private home", "verdict cache"), artifacts_dir: api.join(root, "private home", "products"), builds_dir: api.join(root, "private home", "source and final"),
    build_dir: api.join(root, "account data", "compiler units"), local_identities_file: api.join(root, "account data", "identities.json"), unit_use_dir: api.join(root, "account data", "unit history"),
    compile_lane_lock: api.join(root, "account data", "compile.lock"), shared_retention_lock: api.join(root, "account data", "retention.lock"), shared_usage_dir: api.join(root, "account data", "live users") });
  for (const [api, root] of [[path.posix, "/runner"], [path.win32, "D:\\runner"]]) {
    const paths = reported(api, root), actual = gateCachePaths(paths, api);
    assert.deepEqual(Object.keys(actual), CACHE_FIELDS);
    for (const key of CACHE_FIELDS) assert.equal(actual[key], paths[key].split(api.sep).join("/"), "the engine's nonstandard path is retained");
    for (const [key, value] of [["build_dir", paths.shared_root], ["cache_dir", paths.home], ["unit_use_dir", paths.shared_usage_dir], ["build_dir", paths.compile_lane_lock], ["artifacts_dir", paths.cache_dir], ["build_dir", "relative"], ["build_dir", paths.build_dir + "\nforeign"]]) {
      assert.throws(() => gateCachePaths({ ...paths, [key]: value }, api), /gate paths:/, `${key}: ${value}`);
    }
    assert.throws(() => gateCachePaths({ ...paths, shared_retention_lock: undefined }, api), /shared_retention_lock/);
  }
});

test("RR-02: the rendered save decision sees shared units and per-workspace outputs, ignoring a repeat", (t) => {
  const block = step(renderCi(MODES.incremental), "Did the gate compile anything this run");
  const script = block.split("node --input-type=commonjs <<'GATE_CHANGED'\n")[1].split("\n          GATE_CHANGED")[0].replace(/^ {10}/gm, "");
  assert.equal(script, GATE_CACHE_CHANGED_SCRIPT, "execute exactly the rendered source");
  const temp = mkdtempSync(path.join(os.tmpdir(), "rk gate cache "));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const home = path.join(temp, "private home"), shared = path.join(temp, "account cache");
  const paths = { cache_dir: path.join(home, "cache"), artifacts_dir: path.join(home, "artifacts"), builds_dir: path.join(home, "builds"),
    build_dir: path.join(shared, "actual compiler units"), local_identities_file: path.join(shared, "identities.json"), unit_use_dir: path.join(shared, "unit use") };
  writeFileSync(path.join(temp, "gate-cache-paths.json"), JSON.stringify(paths));
  const output = path.join(temp, "github-output");
  const mark = (file, time) => {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, "data");
    utimesSync(file, time, time);
  };
  const changed = () => {
    writeFileSync(output, "");
    const run = spawnSync(process.execPath, ["--input-type=commonjs"], {
      input: script, encoding: "utf8", env: { RUNNER_TEMP: temp, GITHUB_OUTPUT: output },
    });
    assert.equal(run.status, 0, run.stderr);
    return readFileSync(output, "utf8").trim();
  };
  const marker = path.join(temp, "gate-home-restored");
  mark(marker, 100);
  mark(path.join(home, "builds/repo/src/lib.rs"), 110);
  mark(path.join(home, "builds/repo/target/old"), 110);
  mark(path.join(home, "builds/repo/out/app/.gate-last-built.json"), 110);
  mark(path.join(home, "cargo-build/obsolete-location"), 110);
  mark(paths.local_identities_file, 110);
  mark(path.join(paths.unit_use_dir, "recently-used.json"), 110);
  assert.equal(changed(), "changed=false", "a copied source, obsolete target and gate use marker are not builds");
  mark(path.join(home, "builds/repo/out/other/release/tool"), 120);
  assert.equal(changed(), "changed=true", "another workspace produced output without a shared build folder");
  mark(marker, 130);
  mark(path.join(paths.build_dir, "release/build/crate/unit"), 140);
  assert.equal(changed(), "changed=true", "a shared intermediate changed without a new executable");
  mark(marker, 150);
  for (const name of [".rustc_info.json", ".cargo-lock", ".cargo-build-lock"]) mark(path.join(paths.build_dir, name), 160);
  assert.equal(changed(), "changed=false", "a warm repeat with only tool metadata changed");
  rmSync(marker);
  assert.equal(changed(), "changed=false", "no save decision without a completed restore boundary");
});

test("ciIncremental stops on a miss unless an approved seeding dispatch (D15)", () => {
  const content = renderCi(MODES.incremental);
  // D15: a seeding approval can reach the job only through a dispatch input.
  assert.match(content, /\n  workflow_dispatch:\n    inputs:\n      request_id:[\s\S]*?      expected_sha:[\s\S]*?      expected_tree:[\s\S]*?      seed_rust_cache:\n[\s\S]*?type: boolean\n        default: false\n/, "the seeding input sits beside the gate's three");
  const stop = step(content, "Stop on a gate home cache miss (D15)");
  assert.ok(stop.includes("MATCHED: ${{ steps.gate-home.outputs.cache-matched-key }}"));
  assert.ok(stop.includes("RK_CACHE_MISS (D15)") && stop.includes("exit 1"), "a miss stops the job");
  assert.ok(stop.includes("SEED: ${{ github.event_name == 'workflow_dispatch' && inputs.seed_rust_cache }}"), "only a seeding dispatch builds cold (7580608696: explicit admission)");
  assert.ok(!/label|TOOLCHAIN_BASE|github\.event\.before/.test(stop), "no label or push route to a cold build");
  assert.ok(!/\n {8}if: /.test(stop), "the stop is not behind the Rust change detection");
  const ciJob = content.slice(content.indexOf("\n  ci:\n"));
  assert.ok(ciJob.indexOf("Check out the RustRight gate") < ciJob.indexOf("Read reusable cache paths") && ciJob.indexOf("Read reusable cache paths") < ciJob.indexOf("Stop on a gate home cache miss"), "the pinned engine must answer paths before restore/admission");
  assert.ok(stop.includes("Application compilation has not started"), "gate bootstrap is distinguished from application compilation");
  assert.ok(ciJob.indexOf("Stop on a gate home cache miss") < ciJob.indexOf("Install the pinned class A scan tools"), "a refused cold compile does not install the remaining scan tools");
  assert.ok(content.indexOf("Stop on a gate home cache miss") < content.indexOf("--to compile"), "admission still precedes application compilation");
  // The save stays default-branch only, so a seeding dispatch of another branch builds cold and saves nothing.
  assert.ok(step(content, "Did the gate compile anything this run").includes(TIP));
});

test("the pinned toolchain is installed on every leg the cache key is read on, and before it", () => {
  // The key carries the toolchain id (`rustc -Vv`). An install behind a narrower condition than the id step's lets a
  // leg name the runner's own toolchain, miss the seeded entry and, under ciIncremental, stop on a commit that changed
  // no Rust (orthic#36, the reviewer's rejection of rightkit#2269).
  const condition = (block) => /\n {8}if: (.+)/.exec(block)?.[1] ?? null;
  for (const [mode, manifest] of Object.entries(MODES)) {
    const content = renderCi(manifest);
    const ciJob = content.slice(content.indexOf("\n  ci:\n"));
    const at = ciJob.indexOf("      - uses: dtolnay/rust-toolchain@");
    assert.ok(at >= 0, `${mode}: the toolchain install is rendered`);
    assert.equal(ciJob.indexOf("      - uses: dtolnay/rust-toolchain@", at + 1), -1, `${mode}: one toolchain install`);
    const install = ciJob.slice(at, ciJob.indexOf("\n      - ", at + 1));
    const readers = ["Name the Rust toolchain for the gate home's cache key", "Restore the gate's home of the newest default-branch run", mode === "incremental" ? "Stop on a gate home cache miss (D15)" : "Say whether the gate's home was restored"];
    for (const name of readers) {
      const reader = step(ciJob, name);
      assert.ok(condition(install) === null || condition(install) === condition(reader), `${mode}: the install runs only "${condition(install)}", and "${name}" runs "${condition(reader) ?? "always"}"`);
      assert.ok(at < ciJob.indexOf(`      - name: ${name}`), `${mode}: the install comes before "${name}"`);
    }
    assert.equal(condition(install), null, `${mode}: every leg installs the pinned toolchain`);
  }
});

test("the toolchain id names a toolchain even when no declared workspace folder exists", { skip: process.platform === "win32" }, () => {
  // With no `rustCache` the workspaces default to ["engine"]; a checkout without that folder gave the digest of nothing,
  // a constant that ignored the toolchain (orthic#36, the reviewer's nit in 7639718331).
  const block = step(renderCi(MODES.plain), "Name the Rust toolchain for the gate home's cache key");
  const script = block.slice(block.indexOf("        run: |\n") + "        run: |\n".length).split("\n").map((line) => line.replace(/^ {10}/, "")).join("\n");
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-toolchain-id-"));
  try {
    // Keep the toolchain fixture in this shell. A PATH lookup can select the runner's
    // compiler instead, so the expected id then depends on the runner image.
    const fixture = 'rustc() { [[ "$1" == "-Vv" ]] || return 1; printf "rustc %s\\ndir: %s\\n" "$FIXTURE_VERSION" "${PWD##*/}"; }';
    const idOf = (cwd, workspaces, version) => {
      const out = path.join(dir, `out-${Math.random().toString(16).slice(2)}`);
      const result = spawnSync("bash", ["--noprofile", "--norc", "-c", `${fixture}\n${script}`], { cwd, encoding: "utf8", env: { PATH: process.env.PATH, WORKSPACES: workspaces, GITHUB_OUTPUT: out, FIXTURE_VERSION: version } });
      assert.equal(result.status, 0, result.stderr);
      return /^id=([0-9a-f]{16})$/m.exec(readFileSync(out, "utf8"))[1];
    };
    const digest = (text) => createHash("sha256").update(text).digest("hex").slice(0, 16);
    const empty = path.join(dir, "empty");
    const repo = path.join(dir, "repo");
    mkdirSync(empty);
    mkdirSync(path.join(repo, "engine"), { recursive: true });
    mkdirSync(path.join(repo, "app"));
    assert.equal(idOf(empty, "engine", "1.98.0"), digest("rustc 1.98.0\ndir: empty\n"), "no workspace folder: the checkout root's toolchain");
    assert.notEqual(idOf(empty, "engine", "1.98.0"), idOf(empty, "engine", "1.100.0"), "and the id moves with the toolchain");
    assert.notEqual(idOf(empty, "engine", "1.98.0"), digest(""), "never the digest of nothing");
    assert.equal(idOf(repo, "engine", "1.98.0"), digest("rustc 1.98.0\ndir: engine\n"), "one workspace: its own rustc, the bytes the id had before");
    assert.equal(idOf(repo, "engine app missing", "1.98.0"), digest("rustc 1.98.0\ndir: engine\nrustc 1.98.0\ndir: app\n"), "several: each present folder in order, a missing one skipped");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("without ciIncremental a miss builds cold and says so: no stop, no seeding input", () => {
  const content = renderCi(MODES.plain);
  assert.ok(content.includes("\n  workflow_dispatch:\n    inputs:\n      request_id:") && !content.includes("seed_rust_cache"), "the gate's dispatch only");
  assert.ok(!content.includes("Stop on a gate home cache miss") && !content.includes("RK_CACHE_MISS"));
  const say = step(content, "Say whether the gate's home was restored");
  assert.ok(say.includes("RK_CACHE_COLD") && !say.includes("exit 1"), "a miss is a warning");
  assert.ok(say.includes('touch "$RUNNER_TEMP/gate-home-restored"'), "the restore time is marked for the save's comparison");
});

test("the regenerate lane reads the gate's home and never saves it", () => {
  const content = render({ ...base, lanes: ["ci", "regenerate"], regenerate: { script: "regen" } }, "regenerate");
  assert.ok(!content.includes("Swatinem/rust-cache") && !content.includes("actions/cache/save@") && !/uses: actions\/cache@/.test(content), "no rust-cache step, no save step and no cache step that saves when the job ends");
  const restore = step(content, "Restore the gate's home of the newest default-branch run (never saved here)");
  for (const p of CACHE_PATHS) assert.ok(restore.includes(`\n            ${p}\n`), `restores ${p}`);
  assert.ok(restore.includes("\n        uses: actions/cache/restore@"), "a restore-only step");
  assert.ok(restore.endsWith(`          restore-keys: |\n            fixture-gate-\${{ runner.os }}-${GATE}-`), "the newest entry of its OS and gate commit");
  assert.ok(restore.includes("\n        if: steps.changes.outputs.changed == 'true'\n"), "only when there is a regenerated tree to gate");
  const discovery = step(content, "Read reusable cache paths from the pinned gate");
  assert.ok(discovery.includes("\n        if: steps.changes.outputs.changed == 'true'\n"));
  assert.ok(content.indexOf(GATE_ON_RUNNER_STEP_NAME) < content.indexOf("Read reusable cache paths") && content.indexOf("Read reusable cache paths") < content.indexOf("Restore the gate's home"));
  assert.ok(content.indexOf("Restore the gate's home") < content.indexOf("--to compile"), "restored before the door");
  assert.ok(!/CARGO_INCREMENTAL|CARGO_PROFILE_/.test(content), "no variable the gate would not hand to a step");
});

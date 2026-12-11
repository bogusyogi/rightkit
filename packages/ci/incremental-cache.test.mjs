// FAULT-LIST row 18 (bogusyogi/orthic#36): with ciIncremental the template cached the target through Swatinem/rust-cache,
// which never saves again on an exact key hit, so CI kept restoring its first snapshot. The ci job now restores the newest
// default-branch entry and every dispatch that builds the default branch's tip saves a new one (GC-T25: no push starts CI). A manifest without ciIncremental is unchanged.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { validateManifest } from "./manifest.mjs";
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

function renderCi(manifest) {
  assert.deepEqual(validateManifest(manifest).errors, []);
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-inc-"));
  try {
    writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
    return renderLanes(manifest, dir).find((file) => file.lane === "ci").content;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const step = (content, name) => {
  const at = content.indexOf(`      - name: ${name}`);
  assert.ok(at >= 0, `step "${name}" is rendered`);
  const next = content.indexOf("\n      - ", at + 1);
  return content.slice(at, next < 0 ? undefined : next);
};

test("ciIncremental restores the newest entry and saves a new one on every default-branch tip dispatch", () => {
  const content = renderCi({ ...base, ciIncremental: true });
  assert.ok(!content.includes("Swatinem/rust-cache"), "no rust-cache step (it never re-saves on an exact hit)");
  const restore = step(content, "Restore the Rust build cache of the newest default-branch run");
  const save = step(content, "Save the Rust build cache for the next run");
  for (const s of [restore, save]) {
    for (const p of ["~/.cargo/registry/index/", "~/.cargo/registry/cache/", "~/.cargo/git/db/", "engine/target", "            target"]) assert.ok(s.includes(p), `caches ${p.trim()}`);
  }
  const key = /\n          key: (.+)/.exec(save)?.[1];
  assert.ok(key.endsWith("-${{ github.run_id }}-${{ github.run_attempt }}"), "a new key per run, so each default-branch dispatch saves");
  assert.ok(restore.includes(`key: ${key}`), "restore and save name the same key");
  const prefix = key.replace("-${{ github.run_id }}-${{ github.run_attempt }}", "");
  assert.ok(restore.includes(`            ${prefix}-\n`), "falls back to the newest entry of the same toolchain and Cargo.lock");
  assert.ok(restore.includes(`            ${prefix.replace("-${{ hashFiles('**/Cargo.lock') }}", "")}-`), "then to the newest of the same toolchain");
  assert.ok(key.includes("${{ steps.rust-toolchain-id.outputs.id }}"), "the key names the toolchain");
  assert.ok(content.indexOf("id: rust-toolchain-id") < content.indexOf("Restore the Rust build cache"), "the toolchain id comes first");
  const changedIf = step(content, "Did this run compile anything");
  assert.ok(changedIf.includes("github.ref_name == github.event.repository.default_branch && inputs.expected_sha == github.sha"), "saves on a dispatch of the default branch's own tip");
  assert.ok(!/github\.event_name == 'push'|pull_request/.test(changedIf), "no push or pull request route");
  assert.ok(content.indexOf("Save the Rust build cache") > content.indexOf("--to compile"), "saved after the gate's compile");
  assert.ok(!/sccache|RUSTC_WRAPPER/.test(content), "W1: no sccache or RUSTC_WRAPPER anywhere in rendered CI");
});

test("ciIncremental stops on a miss unless an approved seeding dispatch, and saves only what changed", () => {
  const content = renderCi({ ...base, ciIncremental: true });
  // D15: a seeding approval can reach the job only through a dispatch input.
  assert.match(content, /\n  workflow_dispatch:\n    inputs:\n      request_id:[\s\S]*?      expected_sha:[\s\S]*?      expected_tree:[\s\S]*?      seed_rust_cache:\n[\s\S]*?type: boolean\n        default: false\n/, "the seeding input sits beside the gate's three");
  const stop = step(content, "Stop on a Rust build cache miss (D15)");
  assert.ok(stop.includes("MATCHED: ${{ steps.rust-cache.outputs.cache-matched-key }}"));
  assert.ok(stop.includes("RK_CACHE_MISS (D15)") && stop.includes("exit 1"), "a miss stops the job");
  assert.ok(stop.includes("SEED: ${{ github.event_name == 'workflow_dispatch' && inputs.seed_rust_cache }}"), "only a seeding dispatch builds cold (7580608696: explicit admission)");
  assert.ok(content.indexOf("Stop on a Rust build cache miss") < content.indexOf("--to compile"), "the stop comes before the compile");
  // Size (7572424836: about 2 GB per OS per entry): save only when something compiled, then keep one entry per OS.
  const changed = step(content, "Did this run compile anything");
  assert.ok(changed.includes("-newer \"$RUNNER_TEMP/rust-cache-restored\""), "compares the target with the restore time");
  assert.ok(changed.includes("TARGETS: engine/target target $RUNNER_TEMP/gate-home/builds $RUNNER_TEMP/gate-home/cache"));
  const save = step(content, "Save the Rust build cache for the next run");
  assert.ok(save.includes("steps.rust-cache-changed.outputs.changed == 'true'"), "an unchanged target is not saved again");
  // 7573345560 point 1: the ci job builds pull-request code, so it keeps contents: read; the prune is its own job.
  const ciJob = content.slice(content.indexOf("\n  ci:\n"), content.indexOf("\n  rust-cache-prune:\n"));
  assert.ok(!ciJob.includes("actions: write") && !ciJob.includes("gh cache delete"), "the ci job cannot delete caches");
  const pruneJob = content.slice(content.indexOf("\n  rust-cache-prune:\n"));
  assert.ok(pruneJob.includes("    needs: [ci]\n"));
  assert.match(pruneJob, /    if: \$\{\{ needs\.ci\.result == 'success' && github\.ref_name == github\.event\.repository\.default_branch && inputs\.expected_sha == github\.sha \}\}\n/, "default-branch tip dispatches only");
  assert.ok(pruneJob.includes("    permissions:\n      actions: write\n    steps:"), "only actions: write, no contents");
  assert.ok(!pruneJob.includes("actions/checkout") && !/\b(pnpm|npm|cargo|node) /.test(pruneJob), "checks out and runs no repository code");
  assert.ok(pruneJob.includes("--sort created_at --order desc") && pruneJob.includes("cut -d- -f1-2"), "keeps the newest entry of each OS and toolchain");
});

test("ciIncremental admits a cold build only by an explicit seeding dispatch, never by a label or a push", () => {
  const content = renderCi({ ...base, ciIncremental: true });
  const stop = step(content, "Stop on a Rust build cache miss (D15)");
  assert.ok(!/label|TOOLCHAIN_BASE|github\.event\.before/.test(stop), "no label or push route to a cold build");
  assert.ok(stop.includes("RK_CACHE_MISS (D15)") && stop.includes("exit 1"));
  // A25/A26: Legion's rust-toolchain.toml is engine/'s; rustc at the root would name another toolchain than the one that compiles.
  const id = step(content, "Name the Rust toolchain for the build cache key");
  assert.ok(id.includes("WORKSPACES: engine .") && id.includes('(cd "$w" && rustc -Vv)'), "each workspace's own rustc names the key");
  // The save stays default-branch only, so a seeding dispatch of a pull request's branch builds cold and saves nothing.
  assert.match(step(content, "Did this run compile anything"), /github\.ref_name == github\.event\.repository\.default_branch/);

});

test("a manifest without ciIncremental keeps rust-cache, omits sccache (W1), and caches Go-gate home", () => {
  const content = renderCi(base);
  assert.ok(content.includes("Swatinem/rust-cache@6323deb102c322ba6fcbdcafc7e3dddab59af2b6"));
  assert.ok(content.includes("          cache-workspace-crates: false"));
  assert.ok(!content.includes("Save the Rust build cache"));
  assert.ok(!content.includes("rust-toolchain-id"));
  assert.ok(content.includes("\n  workflow_dispatch:\n    inputs:\n      request_id:") && !content.includes("seed_rust_cache:"), "the gate's dispatch only: no seeding input without ciIncremental");
  assert.ok(!content.includes("Stop on a Rust build cache miss"));
  assert.ok(!content.includes("rust-cache-prune") && !content.includes("actions: write\n    steps:\n      - uses: actions/checkout"), "no prune job, no write permission");
  assert.ok(!/sccache|RUSTC_WRAPPER/.test(content), "W1: no sccache or RUSTC_WRAPPER anywhere");
  assert.ok(content.includes("Restore the Go gate build cache") && content.includes("Save the Go gate build cache"), "Go gate cache persists for 0-crate non-Rust hits");
});

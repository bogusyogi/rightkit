// FAULT-LIST row 18 (bogusyogi/orthic#36): with ciIncremental the template cached the target through Swatinem/rust-cache,
// which never saves again on an exact key hit, so CI kept restoring its first snapshot. The ci job now restores the newest
// default-branch entry and every default-branch push saves a new one. A manifest without ciIncremental is unchanged.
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
  matrix: { os: ["macos-15", "windows-2025"], node: ["26.8.1"] },
  packageManager: "pnpm@12.16.1",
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

test("ciIncremental restores the newest entry and saves a new one on every default-branch push", () => {
  const content = renderCi({ ...base, ciIncremental: true });
  assert.ok(!content.includes("Swatinem/rust-cache"), "no rust-cache step (it never re-saves on an exact hit)");
  const restore = step(content, "Restore the Rust build cache of the newest default-branch run");
  const save = step(content, "Save the Rust build cache for the next run (pushes to the default branch only)");
  for (const s of [restore, save]) {
    for (const p of ["~/.cargo/registry/index/", "~/.cargo/registry/cache/", "~/.cargo/git/db/", "engine/target", "            target"]) assert.ok(s.includes(p), `caches ${p.trim()}`);
  }
  const key = /\n          key: (.+)/.exec(save)?.[1];
  assert.ok(key.endsWith("-${{ github.run_id }}-${{ github.run_attempt }}"), "a new key per run, so each push saves");
  assert.ok(restore.includes(`key: ${key}`), "restore and save name the same key");
  const prefix = key.replace("-${{ github.run_id }}-${{ github.run_attempt }}", "");
  assert.ok(restore.includes(`            ${prefix}-\n`), "falls back to the newest entry of the same toolchain and Cargo.lock");
  assert.ok(restore.includes(`            ${prefix.replace("-${{ hashFiles('**/Cargo.lock') }}", "")}-`), "then to the newest of the same toolchain");
  assert.ok(key.includes("${{ steps.rust-toolchain-id.outputs.id }}"), "the key names the toolchain");
  assert.ok(content.indexOf("id: rust-toolchain-id") < content.indexOf("Restore the Rust build cache"), "the toolchain id comes first");
  assert.match(save, /github\.event_name == 'push' && github\.ref_name == github\.event\.repository\.default_branch/);
  assert.ok(content.indexOf("Save the Rust build cache") > content.indexOf("--to compile"), "saved after the gate's compile");
  assert.ok(content.includes('RUSTC_WRAPPER: ""'), "sccache stays off with CARGO_INCREMENTAL=1");
});

test("a manifest without ciIncremental keeps rust-cache and sccache and saves nothing extra", () => {
  const content = renderCi(base);
  assert.ok(content.includes("Swatinem/rust-cache@6323deb102c322ba6fcbdcafc7e3dddab59af2b6"));
  assert.ok(content.includes("          cache-workspace-crates: false"));
  assert.ok(!content.includes("Save the Rust build cache"));
  assert.ok(!content.includes("rust-toolchain-id"));
  assert.ok(content.includes("'sccache'"));
});

import assert from "node:assert/strict";
import { withoutGit } from "./test-support/fixture-git.mjs";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { guardCommand } from "./app-check.mjs";
import {
  assertInsideSource,
  assertReleaseSource,
  gitRootOf,
  isSnapshotSource,
  resolveReleaseSource,
  snapshotSourceIdentity,
  sourceRootOf,
} from "./release-source-identity.mjs";
import { expandMacPackageTarget } from "./package-recipe-targets.mjs";
import { isSplitArtifactEnv, resolveArtifactPath, splitArtifactContext } from "./release-artifact-path.mjs";
import { resolveReleaseLayout } from "./release-state.mjs";
import { SourceSplitError, goGateRepoKey, readSourceSplit } from "./source-split.mjs";
import { doorRefusal } from "./door.mjs";

const real = (p) => fs.realpathSync.native(p);

function git(cwd, args) {
  if (withoutGit(cwd, args)) return "";
  const r = spawnSync("git", args, { cwd, encoding: "utf8" });
  assert.equal(r.status, 0, `git ${args.join(" ")} failed in ${cwd}: ${r.stderr}`);
  return r.stdout.trim();
}

function makePrimaryRepo(root) {
  fs.mkdirSync(path.join(root, "tauri-app-next", "src-tauri"), { recursive: true });
  fs.writeFileSync(path.join(root, "tauri-app-next", "right-release.config.mjs"), "export default { schema: 1, app: 'heardright' };\n");
  fs.writeFileSync(path.join(root, "tauri-app-next", "src-tauri", "Cargo.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\n");
  git(root, ["init", "-q", "-b", "main"]);
  git(root, ["config", "user.email", "test@example.com"]);
  git(root, ["config", "user.name", "Test"]);
  git(root, ["remote", "add", "origin", "https://github.com/bogusyogi/heardright.git"]);
  git(root, ["add", "."]);
  git(root, ["commit", "-q", "-m", "initial"]);
  const commit = git(root, ["rev-parse", "HEAD"]);
  const tree = git(root, ["rev-parse", `${commit}^{tree}`]);
  const commonDir = real(path.resolve(root, git(root, ["rev-parse", "--git-common-dir"])));
  return { root: real(root), commit, tree, commonDir };
}

/** Replicate Go gate commit.go:linkGit exact snapshot layout under $GATE_HOME/builds/<rkey>/src. */
function makeGoGateSnapshot({ gateHome, repo, commit = repo.commit, rkey = goGateRepoKey(repo.commonDir), alternatesTarget = path.join(repo.commonDir, "objects") }) {
  const snapshot = path.join(gateHome, "builds", rkey, "src");
  const gitDir = path.join(snapshot, ".git");
  fs.mkdirSync(path.join(gitDir, "objects", "info"), { recursive: true });
  fs.mkdirSync(path.join(gitDir, "refs", "tags"), { recursive: true });
  fs.mkdirSync(path.join(snapshot, "tauri-app-next", "src-tauri"), { recursive: true });
  fs.copyFileSync(
    path.join(repo.root, "tauri-app-next", "right-release.config.mjs"),
    path.join(snapshot, "tauri-app-next", "right-release.config.mjs"),
  );
  fs.copyFileSync(
    path.join(repo.root, "tauri-app-next", "src-tauri", "Cargo.toml"),
    path.join(snapshot, "tauri-app-next", "src-tauri", "Cargo.toml"),
  );
  fs.writeFileSync(path.join(gitDir, "HEAD"), `${commit}\n`);
  fs.writeFileSync(path.join(gitDir, "config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tautocrlf = false\n");
  fs.writeFileSync(path.join(gitDir, "packed-refs"), "");
  fs.writeFileSync(path.join(gitDir, "objects", "info", "alternates"), `${alternatesTarget}\n`);
  return real(snapshot);
}

test("a gate step in the repository's own folder builds from that folder, and a folder at another commit does not", () => {
  const tmp = real(fs.mkdtempSync(path.join(os.tmpdir(), "rk-go-in-place-")));
  try {
    const repo = makePrimaryRepo(path.join(tmp, "heardright"));
    const appRoot = path.join(repo.root, "tauri-app-next");
    const target = path.join(tmp, "gate-home", "builds", goGateRepoKey(repo.commonDir), "out", "tauri-app-next");
    const env = { GATE_COMMIT: repo.commit, GATE_HOME: path.join(tmp, "gate-home"), GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "build", CARGO_TARGET_DIR: target };
    const split = readSourceSplit({ env, cwd: appRoot });
    assert.deepEqual({ ...split }, {
      checkout: repo.root, snapshot: repo.root, commit: repo.commit, tree: repo.tree, appDir: "tauri-app-next", commonDir: repo.commonDir,
      appRoot, checkoutAppRoot: appRoot, stage: "build",
    });
    const source = resolveReleaseSource({ cwd: appRoot, env });
    assert.doesNotThrow(() => assertReleaseSource(source, { commandId: "right-release build", env, skipCleanCheck: true }));
    assert.doesNotThrow(() => assertInsideSource(source, path.join(appRoot, "right-release.config.mjs"), "the release config"));
    // The build output is outside the app, in the gate's own folder: ViewRight's first build on disk was refused for that.
    assert.equal(isSplitArtifactEnv(env, appRoot), true);
    const context = splitArtifactContext({ cwd: appRoot, env, resolveTargetRoot: () => target });
    assert.equal(resolveArtifactPath("src-tauri/target/release/app", context), path.join(target, "release", "app"));

    fs.writeFileSync(path.join(repo.root, "later.txt"), "later\n");
    git(repo.root, ["add", "."]);
    git(repo.root, ["commit", "-q", "-m", "later"]);
    assert.equal(readSourceSplit({ env, cwd: path.join(appRoot, "src-tauri") }), null);
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
});

test("readSourceSplit and resolveReleaseSource recognize Go gate linkGit snapshot for both GATE_LANE=package and GATE_LANE=build", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-go-split-"));
  try {
    const repo = makePrimaryRepo(path.join(tmp, "heardright"));
    const gateHome = path.join(tmp, "gate-home");
    const snapshot = makeGoGateSnapshot({ gateHome, repo });
    const snapshotAppRoot = path.join(snapshot, "tauri-app-next");
    const snapshotConfigPath = path.join(snapshotAppRoot, "right-release.config.mjs");

    // Dirty the primary checkout to prove snapshot builds read only the snapshot and still resolve primary vault/origin.
    fs.writeFileSync(path.join(repo.root, "UNTRACKED.txt"), "primary dirty\n");

    for (const lane of ["package", "build"]) {
      const env = {
        GATE_COMMIT: repo.commit,
        GATE_HOME: gateHome,
        GATE_WORKSPACE: "tauri-app-next",
        GATE_LANE: lane,
      };
      const split = readSourceSplit({ env, cwd: snapshotAppRoot });
      assert.ok(split, `expected Go gate split for GATE_LANE=${lane}`);
      assert.equal(split.checkout, repo.root);
      assert.equal(split.snapshot, snapshot);
      assert.equal(split.commit, repo.commit);
      assert.equal(split.tree, repo.tree);
      assert.equal(split.appDir, "tauri-app-next");
      assert.equal(split.appRoot, snapshotAppRoot);
      assert.equal(split.checkoutAppRoot, path.join(repo.root, "tauri-app-next"));
      assert.equal(split.commonDir, repo.commonDir);
      assert.equal(split.stage, lane);

      const source = resolveReleaseSource({ cwd: snapshotAppRoot, env });
      assert.equal(isSnapshotSource(source), true);
      assert.equal(gitRootOf(source), repo.root);
      assert.equal(sourceRootOf(source), snapshot);
      assert.doesNotThrow(() => assertReleaseSource(source, { commandId: "right-release build", env, skipCleanCheck: true }));
      assert.doesNotThrow(() => assertInsideSource(source, snapshotConfigPath, "the release config"));

      // Vault root resolves to primary checkout's .right-release/, NOT inside the snapshot.
      const layout = resolveReleaseLayout({ repoRoot: gitRootOf(source), configPath: snapshotConfigPath });
      assert.equal(layout.vaultRoot, path.join(repo.root, ".right-release"));

      // Origin remote is read from primary checkout even though snapshot .git/config has no remotes.
      const identity = snapshotSourceIdentity(source);
      assert.equal(identity.commit, repo.commit);
      assert.equal(identity.tree, repo.tree);
      assert.equal(identity.repositoryIdentity, "https://github.com/bogusyogi/heardright");

      // Running at snapshot root resolves appDir === ".".
      const rootSplit = readSourceSplit({ env, cwd: snapshot });
      assert.ok(rootSplit);
      assert.equal(rootSplit.appDir, ".");
      assert.equal(rootSplit.appRoot, snapshot);
      assert.equal(rootSplit.checkoutAppRoot, repo.root);

      // Split artifact resolution and macPackage recipe remap src-tauri/target/ to Go gate CARGO_TARGET_DIR.
      const gateCargoTarget = path.join(tmp, "cargo-build");
      fs.mkdirSync(gateCargoTarget, { recursive: true });
      const gateTargetEnv = { ...env, CARGO_TARGET_DIR: gateCargoTarget };
      assert.equal(isSplitArtifactEnv(gateTargetEnv, snapshotAppRoot), true);
      assert.equal(isSplitArtifactEnv(gateTargetEnv, tmp), false);
      const artifactCtx = splitArtifactContext({
        cwd: snapshotAppRoot,
        env: gateTargetEnv,
        snapshotRoot: snapshot,
        resolveTargetRoot: () => gateCargoTarget,
      });
      assert.equal(artifactCtx.mode, "split");
      assert.equal(
        resolveArtifactPath("src-tauri/target/universal-apple-darwin/release/bundle/macos/HeardRight.app", artifactCtx),
        path.join(gateCargoTarget, "universal-apple-darwin", "release", "bundle", "macos", "HeardRight.app"),
      );
      const expandedMac = expandMacPackageTarget(
        {
          signed: true,
          macPackage: { universal: true, profile: "release", cargoTargetRoot: true },
          notarize: { app: "src-tauri/target/universal-apple-darwin/release/bundle/macos/HeardRight.app", file: "HeardRight_0.1.264_universal.dmg", profile: "apple-dev-notary" },
          sign: { prePackageFiles: [{ file: "src-tauri/target/universal-apple-darwin/release/bundle/macos/HeardRight.app", entitlements: "src-tauri/entitlements.plist" }] },
        },
        { appRoot: snapshotAppRoot, config: { app: "heardright", version: "0.1.264" }, env: gateTargetEnv, resolveTargetRoot: () => gateCargoTarget },
      );
      assert.equal(
        expandedMac.notarize.app,
        path.join(gateCargoTarget, "universal-apple-darwin", "release", "bundle", "macos", "HeardRight.app"),
      );
      assert.equal(
        expandedMac.sign.prePackageFiles[0].file,
        path.join(gateCargoTarget, "universal-apple-darwin", "release", "bundle", "macos", "HeardRight.app"),
      );

      // guardCommand skips redundant Class A lint checks inside Go gate post-Class-A lanes (GC-A27).
      let appCheckRan = false;
      const refused = guardCommand({
        args: ["package", "--config", "right-release.config.mjs", "--platform", "mac"],
        cwd: snapshotAppRoot,
        env,
        source: { repo: split.checkout, commit: split.commit, snapshot: split.snapshot, tree: split.tree, commonDir: split.commonDir },
        run: () => { appCheckRan = true; return { exitCode: 1, lines: ["should not run"], errLines: [] }; },
      });
      assert.equal(refused, null);
      assert.equal(appCheckRan, false);
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("readSourceSplit fails closed on Go gate snapshot HEAD mismatch, repoKey spoofing, bad alternates, and ignores non-snapshot lanes/dirs", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-go-split-neg-"));
  try {
    const repo = makePrimaryRepo(path.join(tmp, "heardright"));
    const otherRepo = makePrimaryRepo(path.join(tmp, "other-repo"));
    const gateHome = path.join(tmp, "gate-home");

    // 1. Non-snapshot lane (check) returns null.
    const validSnap = makeGoGateSnapshot({ gateHome, repo });
    assert.equal(
      readSourceSplit({
        cwd: validSnap,
        env: { GATE_COMMIT: repo.commit, GATE_HOME: gateHome, GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "check" },
      }),
      null,
    );

    // 2. Running in no checkout at all returns null.
    assert.equal(
      readSourceSplit({
        cwd: tmp,
        env: { GATE_COMMIT: repo.commit, GATE_HOME: gateHome, GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "package" },
      }),
      null,
    );

    // 3. Snapshot HEAD differs from GATE_COMMIT -> throws SourceSplitError.
    assert.throws(
      () => readSourceSplit({
        cwd: validSnap,
        env: { GATE_COMMIT: "f".repeat(40), GATE_HOME: gateHome, GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "package" },
      }),
      (err) => err instanceof SourceSplitError && /not GATE_COMMIT/.test(err.message),
    );

    // 4. Spoofed alternates pointing to another repo whose repoKey does not match <rkey> -> throws SourceSplitError.
    const spoofedSnap = makeGoGateSnapshot({
      gateHome: path.join(tmp, "gate-home-spoof"),
      repo,
      rkey: goGateRepoKey(repo.commonDir),
      alternatesTarget: path.join(otherRepo.commonDir, "objects"),
    });
    assert.throws(
      () => readSourceSplit({
        cwd: spoofedSnap,
        env: { GATE_COMMIT: repo.commit, GATE_HOME: path.join(tmp, "gate-home-spoof"), GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "package" },
      }),
      (err) => err instanceof SourceSplitError && /does not match alternates common dir/.test(err.message),
    );

    // 5. Missing alternates -> throws SourceSplitError.
    fs.rmSync(path.join(validSnap, ".git", "objects", "info", "alternates"));
    assert.throws(
      () => readSourceSplit({
        cwd: validSnap,
        env: { GATE_COMMIT: repo.commit, GATE_HOME: gateHome, GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "package" },
      }),
      (err) => err instanceof SourceSplitError && /alternates/.test(err.message),
    );
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("the door asks `gate stored` about the primary checkout, not the snapshot, inside a Go gate step", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-go-door-"));
  try {
    const repo = makePrimaryRepo(path.join(tmp, "heardright"));
    const gateHome = path.join(tmp, "gate-home");
    const snapshot = makeGoGateSnapshot({ gateHome, repo });
    const env = { GATE_COMMIT: repo.commit, GATE_HOME: gateHome, GATE_WORKSPACE: "tauri-app-next", GATE_LANE: "package" };
    // The snapshot has no index; the gate's real one is clean, so answer status as clean and run every other git call for real.
    const run = (cmd, args, opts) => (args[0] === "status" ? { status: 0, stdout: "" } : spawnSync(cmd, args, opts));
    const asked = [];
    const readStored = (o) => { asked.push(o); return { ok: true, problems: [], entries: [] }; };
    assert.equal(doorRefusal({ cwd: path.join(snapshot, "tauri-app-next"), env, command: "right-release web-build", stage: "check", run, readStored }), null);
    assert.equal(asked.length, 1);
    assert.equal(asked[0].repo, repo.root);
    assert.equal(asked[0].commit, repo.commit);

    const refusal = doorRefusal({ cwd: path.join(snapshot, "tauri-app-next"), env: { ...env, GATE_COMMIT: "f".repeat(40) }, command: "right-release web-build", stage: "check", run, readStored });
    assert.match(refusal, /snapshot/);
    assert.equal(asked.length, 1, "a snapshot that does not match the gate step is refused before the gate is asked");
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { expandMacPackageTarget } from "./package-recipe-targets.mjs";

const BUNDLE = "src-tauri/target/universal-apple-darwin/release/bundle/macos/HeardRight.app";
const recipe = () => ({
  signed: true,
  macPackage: { universal: true, profile: "release", cargoTargetRoot: true },
  notarize: { app: BUNDLE, file: "HeardRight_0.1.264_universal.dmg", profile: "apple-dev-notary" },
});

// Packaging outside the gate on a Mac builds in the shared release cache, so Cargo's target folder is
// <RIGHT_RELEASE_CACHE_ROOT>/targets/mac/<app>/<fingerprint>. That folder is RightKit's own, and the
// package recipe must address its bundle instead of refusing it as "outside the app" (HeardRight 0.1.264).
test("a mac package addresses a Cargo target inside the shared release cache", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-shared-cache-"));
  try {
    const appRoot = path.join(tmp, "app");
    const cacheRoot = path.join(tmp, "release-cache");
    const targetDir = path.join(cacheRoot, "targets", "mac", "heardright", "ded7a820ab1c52d6");
    fs.mkdirSync(appRoot, { recursive: true });
    fs.mkdirSync(targetDir, { recursive: true });
    const env = { RIGHT_RELEASE_CACHE_ROOT: cacheRoot, CARGO_TARGET_DIR: targetDir };
    const expanded = expandMacPackageTarget(recipe(), {
      appRoot, config: { app: "heardright", version: "0.1.264" }, env, resolveTargetRoot: () => targetDir,
    });
    assert.equal(expanded.notarize.app, BUNDLE);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("a mac package still refuses a Cargo target outside the app and outside the shared release cache", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-shared-cache-"));
  try {
    const appRoot = path.join(tmp, "app");
    const cacheRoot = path.join(tmp, "release-cache");
    const elsewhere = path.join(tmp, "elsewhere", "target");
    fs.mkdirSync(appRoot, { recursive: true });
    fs.mkdirSync(path.join(cacheRoot, "targets"), { recursive: true });
    fs.mkdirSync(elsewhere, { recursive: true });
    const env = { RIGHT_RELEASE_CACHE_ROOT: cacheRoot, CARGO_TARGET_DIR: elsewhere };
    assert.throws(
      () => expandMacPackageTarget(recipe(), {
        appRoot, config: { app: "heardright", version: "0.1.264" }, env, resolveTargetRoot: () => elsewhere,
      }),
      /is outside the app/,
    );
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

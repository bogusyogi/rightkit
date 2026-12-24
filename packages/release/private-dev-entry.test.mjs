import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { gzipSync } from "node:zlib";
import { spawnSync } from "./background-process.mjs";
import { publishGitHubRelease } from "./github-release.mjs";
import { publishGitHubUpdaterRelease } from "./github-updater-release.mjs";
import { notarizeMacosArtifact } from "./macos-notarization.mjs";
import { expandMacPackageTarget, expandWinPackageTarget } from "./package-recipe-targets.mjs";
import { PRIVATE_DEV_ENTRY_MARKER, assertNoPrivateDevEntry, assertNoQaControl } from "./qa-control-scan.mjs";
import { publicationStore } from "./r2-publication-store.mjs";
import { uploadVerifiedR2File } from "./r2-verified-upload.mjs";
import { signWindowsFiles } from "./sign-windows.mjs";

const REFUSED = /refused: a build with the app's private dev entry point/;
const MACHO = Buffer.from([0xcf, 0xfa, 0xed, 0xfe]);
const binary = (marked) => Buffer.concat([MACHO, Buffer.alloc(64), Buffer.from(marked ? PRIVATE_DEV_ENTRY_MARKER : "plain")]);
const unreachable = () => { throw new Error("a tool ran"); };

function withApp(run) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-dev-entry-"));
  const write = (name, marked) => {
    const file = path.join(tmp, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, binary(marked));
    return file;
  };
  const cleanup = () => fs.rmSync(tmp, { recursive: true, force: true });
  let result;
  try { result = run({ tmp, write }); } catch (error) { cleanup(); throw error; }
  return result instanceof Promise ? result.finally(cleanup) : cleanup();
}
const evidence = (file) => ({ sha256: createHash("sha256").update(fs.readFileSync(file)).digest("hex"), sizeBytes: fs.statSync(file).size });

test("only a build that carries the marker is refused", () => withApp(({ write }) => {
  assert.throws(() => assertNoPrivateDevEntry([write("dev", true)], "here"), REFUSED);
  assertNoPrivateDevEntry([write("shipped", false), undefined, "/does/not/exist"], "here");
  assert.throws(() => assertNoPrivateDevEntry([binary(true)], "here"), REFUSED);
  assert.throws(() => assertNoQaControl([write("dev2", true)]), /private dev entry point/);
}));

test("the dev entry point is found inside archives, and an unreadable archive is refused", () => withApp(({ tmp, write }) => {
  write("in/App.app/app", true);
  write("ok/App.app/app", false);
  const tar = (folder, file) => { assert.equal(spawnSync(process.platform === "win32" ? path.join(process.env.SystemRoot, "System32", "tar.exe") : "tar", ["-czf", path.join(tmp, file), "-C", path.join(tmp, folder), "."]).status, 0); return path.join(tmp, file); };
  assert.throws(() => assertNoPrivateDevEntry([tar("in", "dev.app.tar.gz")], "here"), REFUSED);
  assertNoPrivateDevEntry([tar("ok", "app.tar.gz")], "here");
  assert.throws(() => assertNoPrivateDevEntry([gzipSync(binary(true))], "here"), REFUSED);
  assert.throws(() => assertNoPrivateDevEntry([gzipSync(binary(false)).subarray(0, 20)], "here"), /cannot be inspected/);
}));

test("the dev entry point is found inside a disk image", { skip: process.platform !== "darwin" }, () => withApp(({ tmp, write }) => {
  write("in/App.app/app", true);
  write("ok/App.app/app", false);
  const image = (folder) => { const file = path.join(tmp, `${folder}.dmg`); const made = spawnSync("/usr/bin/hdiutil", ["create", "-quiet", "-fs", "HFS+", "-format", "UDZO", "-srcfolder", path.join(tmp, folder), file], { encoding: "utf8" }); assert.equal(made.status, 0, made.stderr); return file; };
  assert.throws(() => assertNoPrivateDevEntry([image("in")], "here"), REFUSED);
  assertNoPrivateDevEntry([image("ok")], "here");
}));

// The R2 store checks a sealed file as the bytes it will send, not as a path.
test("the dev entry point is found inside a disk image given as bytes, as the R2 store gives it", { skip: process.platform !== "darwin" }, () => withApp(async ({ tmp, write }) => {
  write("in/App.app/app", true);
  write("ok/App.app/app", false);
  const image = (folder) => { const file = path.join(tmp, `${folder}.dmg`); const made = spawnSync("/usr/bin/hdiutil", ["create", "-quiet", "-fs", "HFS+", "-format", "UDZO", "-srcfolder", path.join(tmp, folder), file], { encoding: "utf8" }); assert.equal(made.status, 0, made.stderr); return fs.readFileSync(file); };
  const marked = image("in");
  assert.equal(marked.includes(PRIVATE_DEV_ENTRY_MARKER), false, "the image is compressed, so reading its bytes finds nothing");
  assert.throws(() => assertNoPrivateDevEntry([marked], "here"), REFUSED);
  assertNoPrivateDevEntry([image("ok")], "here");
  const object = { bucket: "public", key: "app/App.dmg" };
  const store = publicationStore({ bucket: "public", objects: [object] }, { dryRun: false, credentials: {}, fetchImpl: unreachable });
  await assert.rejects(store.write(object, { bytes: marked, sizeBytes: marked.length }), REFUSED);
}));

test("macOS notarization refuses the dev entry point inside the app before any tool runs", () => withApp(({ tmp, write }) => {
  const archive = write("App.dmg", false);
  write("App.app/Contents/MacOS/app", true);
  assert.throws(() => notarizeMacosArtifact({ archive, app: path.join(tmp, "App.app"), receiptPath: path.join(tmp, "r.json"), run: unreachable }), REFUSED);
}));

test("Windows production signing refuses the dev entry point before it reads a credential", () => withApp(({ write }) => {
  assert.throws(() => signWindowsFiles([write("app.exe", true)], { ctx: {} }), REFUSED);
}));

test("every upload channel refuses the dev entry point", () => withApp(async ({ tmp, write }) => {
  const file = write("app.exe", true);
  await assert.rejects(uploadVerifiedR2File(file, evidence(file), "app/app.exe", "public", { fetchImpl: unreachable, run: unreachable }), REFUSED);
  const object = { bucket: "public", key: "app/app.exe" };
  const store = publicationStore({ bucket: "public", objects: [object] }, { dryRun: false, credentials: {}, fetchImpl: unreachable });
  await assert.rejects(store.write(object, { file, ...evidence(file) }), REFUSED);
  assert.throws(() => publishGitHubRelease({ kind: "app", tag: "v1", assets: [file], publicationArtifacts: new Map([[file, { file, ...evidence(file) }]]) }, { repo: "o/r", run: unreachable }), REFUSED);
  assert.throws(() => publishGitHubUpdaterRelease({ repo: "o/r", tag: "v1", title: "v1", notes: "", latest: { version: "1.0.0", platforms: {} }, assets: [{ file, evidence: evidence(file) }], stateDir: path.join(tmp, "state"), run: unreachable }), REFUSED);
}));

const DEV = { package: "app-dev", bin: "app-dev" };
const macTarget = (macPackage) => ({ signed: true, macPackage, notarize: { app: "src-tauri/target/aarch64-apple-darwin/release/bundle/macos/App.app", file: "App.dmg", profile: "p" } });
const macApp = (tmp, minimum) => {
  fs.mkdirSync(path.join(tmp, "src-tauri"), { recursive: true });
  fs.writeFileSync(path.join(tmp, "src-tauri/tauri.conf.json"), JSON.stringify({ productName: "App", bundle: { macOS: minimum ? { minimumSystemVersion: minimum } : {} } }));
};
const stepsOf = (command) => JSON.stringify(command);

test("macPackage.devEntry builds with the app build's own Cargo inputs, after the app", () => withApp(({ tmp }) => {
  macApp(tmp, "14.0");
  const text = stepsOf(expandMacPackageTarget(macTarget({ triple: "aarch64-apple-darwin", profile: "release", devEntry: DEV }), { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} }));
  for (const part of ["app-dev", "--locked", "MACOSX_DEPLOYMENT_TARGET", "14.0", "TAURI_CONFIG", "dev-entry-check.mjs", "aarch64-apple-darwin"]) assert.ok(text.includes(part), part);
  assert.ok(text.indexOf("tauri") < text.indexOf("app-dev"), "the app is built first");
}));

test("a sidecar is built with the app build's minimum macOS version, so neither recompiles the other's crates", () => withApp(({ tmp }) => {
  macApp(tmp, "14.0");
  const text = stepsOf(expandMacPackageTarget(macTarget({ triple: "aarch64-apple-darwin", stageSidecars: true }), { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} }));
  const start = text.indexOf("stage-sidecar");
  const step = text.slice(start, text.indexOf("tauri", start));
  assert.match(step, /MACOSX_DEPLOYMENT_TARGET[\\":]+14\.0/);
}));
test("the minimum macOS version follows Tauri: the macOS config wins and null sets none", () => withApp(({ tmp }) => {
  macApp(tmp, "14.0");
  const expand = () => stepsOf(expandMacPackageTarget(macTarget({ triple: "aarch64-apple-darwin", devEntry: DEV }), { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} }));
  const macOnly = (minimumSystemVersion) => fs.writeFileSync(path.join(tmp, "src-tauri/tauri.macos.conf.json"), JSON.stringify({ bundle: { macOS: { minimumSystemVersion } } }));
  macOnly("15.0");
  assert.match(expand(), /MACOSX_DEPLOYMENT_TARGET[\\":]+15\.0/);
  macOnly(null);
  assert.doesNotMatch(expand(), /MACOSX_DEPLOYMENT_TARGET/);
}));

test("dev-entry-check fails a binary without the marker", () => withApp(({ tmp, write }) => {
  const check = () => spawnSync(process.execPath, [path.join(import.meta.dirname, "dev-entry-check.mjs"), "app-dev", "t", "release"], { cwd: tmp, encoding: "utf8", env: { ...process.env, CARGO_TARGET_DIR: path.join(tmp, "target") } });
  fs.mkdirSync(path.join(tmp, "src"));
  fs.writeFileSync(path.join(tmp, "src/main.rs"), "fn main() {}\n");
  fs.writeFileSync(path.join(tmp, "Cargo.toml"), "[package]\nname = \"app-dev\"\nversion = \"1.0.0\"\n[workspace]\n");
  write("target/t/release/app-dev", false);
  const plain = check();
  assert.equal(plain.status, 1);
  assert.match(plain.stderr, /does not carry/);
  write("target/t/release/app-dev", true);
  assert.equal(check().status, 0);
}));

test("devEntry refuses settings it cannot match", () => withApp(({ tmp }) => {
  macApp(tmp);
  const expand = (extra) => () => expandMacPackageTarget(macTarget({ triple: "aarch64-apple-darwin", ...extra }), { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} });
  assert.throws(expand({ devEntry: DEV, features: ["x"] }), /does not support features/);
  assert.throws(expand({ devEntry: { package: "a b", bin: "x" } }), /must be \{ package, bin \}/);
  assert.throws(expand({ devEntry: { ...DEV, extra: 1 } }), /must be \{ package, bin \}/);
  assert.throws(expand({ devEntry: { ...DEV, bin: "App.app" } }), /must be \{ package, bin \}/);
  assert.throws(() => expandMacPackageTarget({ ...macTarget({ triple: "aarch64-apple-darwin", devEntry: DEV }), sign: { prePackageFiles: ["src-tauri/target/release/app-dev"] } }, { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} }), /listed among the files/);
}));

test("winPackage.devEntry is the last step before the app build", () => withApp(({ tmp }) => {
  macApp(tmp);
  fs.writeFileSync(path.join(tmp, "src-tauri/Cargo.toml"), "[package]\nname = \"app\"\nversion = \"1.0.0\"\n");
  const winPackage = { installer: "nsis", productName: "App", updater: false, profile: "release", prepare: [{ cmd: "node", args: ["first.mjs"] }], devEntry: DEV };
  const text = stepsOf(expandWinPackageTarget({ signed: true, winPackage, sign: { prePackageFiles: ["src-tauri/target/x86_64-pc-windows-msvc/release/app.exe"], files: ["src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/App_1.0.0_x64-setup.exe"] } }, { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} }).prePackage);
  const at = (part) => { const index = text.indexOf(part); assert.ok(index >= 0, part); return index; };
  assert.ok(at("first.mjs") < at("app-dev") && at("app-dev") < at("dev-entry-check.mjs"));
  assert.ok(text.includes("x86_64-pc-windows-msvc"));
}));

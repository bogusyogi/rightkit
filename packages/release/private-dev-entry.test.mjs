import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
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
  for (const part of ["app-dev", "--locked", "MACOSX_DEPLOYMENT_TARGET", "14.0", "TAURI_CONFIG", "dev-entry-check.mjs"]) assert.ok(text.includes(part), part);
}));

test("devEntry refuses settings it cannot match", () => withApp(({ tmp }) => {
  macApp(tmp);
  const expand = (extra) => () => expandMacPackageTarget(macTarget({ triple: "aarch64-apple-darwin", ...extra }), { appRoot: tmp, config: { app: "app", version: "1.0.0" }, env: {} });
  assert.throws(expand({ devEntry: DEV, features: ["x"] }), /does not support features/);
  assert.throws(expand({ devEntry: { package: "a b", bin: "x" } }), /must be \{ package, bin \}/);
  assert.throws(expand({ devEntry: { ...DEV, extra: 1 } }), /must be \{ package, bin \}/);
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

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { releasePolicyProblems } from "./release-policy.mjs";

const win = "src-tauri/target/x86_64-pc-windows-msvc/release";
const installer = `${win}/bundle/nsis/Editor_1.2.3_x64-setup.exe`;
const macApp = "src-tauri/target/aarch64-apple-darwin/release/bundle/macos/Editor.app";

function appRoot(t, updater = { pubkey: "key" }) {
  const root = mkdtempSync(path.join(tmpdir(), "rk-policy-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "src-tauri"));
  writeFileSync(path.join(root, "src-tauri", "entitlements.plist"), "<plist/>");
  writeFileSync(path.join(root, "src-tauri", "tauri.conf.json"), JSON.stringify({
    productName: "Editor",
    version: "1.2.3",
    plugins: { updater },
    bundle: { macOS: { signingIdentity: "Developer ID Application: Example (ABCDE12345)", providerShortName: "ABCDE12345" } },
  }));
  return root;
}

function config() {
  return {
    web: { build: [{ cmd: "pnpm", args: ["exec", "right-release", "dist-scan", "--forbid", "__EDITOR_QA__"] }] },
    releasePolicy: {
      signing: { teamId: "ABCDE12345", notaryProfile: "notary", macEntitlements: "src-tauri/entitlements.plist", windowsExe: "editor.exe" },
      qa: { installKind: { mac: "tauri-devid", win: "tauri-authenticode" }, distMarkers: ["__EDITOR_QA__"] },
    },
    targets: {
      win: {
        signed: true,
        signingContract: "windows-raw-exe-authenticode-before-nsis-v1",
        winPackage: { installer: "nsis", updater: true },
        sign: { prePackageFiles: [`${win}/editor.exe`], files: [installer] },
        updater: { artifacts: [{ file: installer, signature: `${installer}.sig` }] },
      },
      mac: {
        signed: true,
        signingContract: "macos-developer-id-notarized-portable-v1",
        macPackage: { triple: "aarch64-apple-darwin", universal: false },
        sign: { prePackageFiles: [{ file: macApp, entitlements: "src-tauri/entitlements.plist" }] },
        notarize: { app: macApp, file: "Editor_1.2.3_aarch64.dmg", profile: "notary" },
        updater: { artifacts: [{ file: "Editor.app.tar.gz", signature: "Editor.app.tar.gz.sig", platform: "darwin-aarch64" }] },
        installer: { artifacts: [{ versionedKey: "editor/versions/1.2.3/Editor.dmg" }] },
      },
    },
    development: {
      targets: { win: { build: [{ cmd: "cargo", args: ["build"] }], install: { kind: "tauri-authenticode" } } },
    },
  };
}

const problems = (t, edit = () => {}, root = appRoot(t), env = {}) => {
  const value = config();
  edit(value);
  return releasePolicyProblems({ config: value, appRoot: root, env, platform: "win32", arch: "x64" });
};

test("a conforming release config has no problem", (t) => {
  assert.deepEqual(problems(t), { failures: [], warnings: [] });
});

test("each signing rule fails the release", (t) => {
  const broken = [
    [(c) => { c.targets.win.signed = false; }, /Windows target must declare signed/],
    [(c) => { c.targets.win.prePackage = []; }, /winPackage/],
    [(c) => { c.targets.win.sign.prePackageFiles = []; }, /raw EXE before NSIS/],
    [(c) => { c.targets.win.sign.files = []; }, /must sign Editor_1\.2\.3_x64-setup\.exe/],
    [(c) => { c.targets.win.updater.artifacts = []; }, /Windows updater artifact/],
    [(c) => { c.targets.mac.macPackage.universal = true; }, /universal: false/],
    [(c) => { c.targets.mac.notarize.profile = "other"; }, /must notarize/],
    [(c) => { c.targets.mac.sign.entitlements = "src-tauri/entitlements.plist"; }, /once/],
    [(c) => { c.targets.mac.installer.artifacts = []; }, /no installer artifact/],
    [(c) => { c.releasePolicy.signing.teamId = "ZZZZZ99999"; }, /providerShortName/],
  ];
  for (const [edit, message] of broken) assert.match(problems(t, edit).failures.join("\n"), message);
});

test("updater endpoints in the Tauri config fail the release", (t) => {
  assert.match(problems(t, () => {}, appRoot(t, { pubkey: "key", endpoints: [] })).failures.join("\n"), /endpoints must be absent/);
});

test("a missing provisioning profile warns, and fails a strict run", (t) => {
  const edit = (c) => { c.releasePolicy.signing.provisioningProfiles = ["src-tauri/helper.provisionprofile"]; };
  assert.equal(problems(t, edit).warnings.length, 1);
  assert.equal(problems(t, edit, appRoot(t), { RIGHT_RELEASE_SIGNING_STRICT: "1" }).failures.length, 1);
});

test("each QA separation rule fails the release", (t) => {
  const broken = [
    [(c) => { c.targets.win.features = ["qa-control"]; }, /shipping release config matches/],
    [(c) => { c.development = {}; }, /development\.targets is missing/],
    [(c) => { c.development.targets.win.build = []; }, /no build step/],
    [(c) => { c.development.targets.win.build[0].args.push("--features", "extra"); }, /no cargo feature/],
    [(c) => { c.development.targets.win.build[0].args.push("--debug"); }, /debug/],
    [(c) => { c.development.targets.win.install.kind = "payload-root"; }, /install\.kind must be tauri-authenticode/],
    [(c) => { c.web.build = []; }, /no longer runs right-release dist-scan/],
    [(c) => { c.releasePolicy.qa.distMarkers.push("__OTHER__"); }, /no longer forbids __OTHER__/],
  ];
  for (const [edit, message] of broken) assert.match(problems(t, edit).failures.join("\n"), message);
});

test("a misspelled setting fails instead of switching a check off", (t) => {
  assert.match(problems(t, (c) => { c.releasePolicy.signng = c.releasePolicy.signing; }).failures.join("\n"), /signng is not a known setting/);
});

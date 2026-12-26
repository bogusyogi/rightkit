import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { windowsTargetTriple } from "./cross-targets.mjs";
import { collectReleasePreflight } from "./preflight.mjs";
import { releasePolicyProblems } from "./release-policy.mjs";

const win = "src-tauri/target/x86_64-pc-windows-msvc/release";
const installer = `${win}/bundle/nsis/Editor_1.2.3_x64-setup.exe`;
const macApp = "src-tauri/target/aarch64-apple-darwin/release/bundle/macos/Editor.app";

const macOS = { signingIdentity: "Developer ID Application: Example (ABCDE12345)", providerShortName: "ABCDE12345", entitlements: "entitlements.plist" };

const nsis = { template: "installer.nsi" };

function appRoot(t, updater = { pubkey: "key" }, bundle = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rk-policy-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "src-tauri"));
  writeFileSync(path.join(root, "src-tauri", "entitlements.plist"), "<plist/>");
  writeFileSync(path.join(root, "src-tauri", "installer.nsi"), "Section\nSectionEnd\n");
  writeFileSync(path.join(root, "src-tauri", "tauri.conf.json"), JSON.stringify({ productName: "Editor", version: "1.2.3", plugins: { updater }, bundle: { macOS, windows: { nsis }, ...bundle } }));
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
      targets: {
        win: { build: [{ cmd: "cargo", args: ["build"] }], install: { kind: "tauri-authenticode" } },
        mac: { build: [{ cmd: "cargo", args: ["build"] }], install: { kind: "tauri-devid" } },
      },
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

test("each remaining signing rule fails the release", (t) => {
  const broken = [
    [(c) => { c.targets.win.signingContract = "other"; }, /Windows target must use windows-raw-exe/],
    [(c) => { c.targets.win.winPackage.installer = "msi"; }, /winPackage/],
    [(c) => { c.targets.win.package = []; }, /winPackage/],
    [(c) => { c.targets.mac.signed = false; }, /macOS target must declare signed/],
    [(c) => { c.targets.mac.signingContract = "other"; }, /macOS target must use macos-developer-id/],
    [(c) => { c.targets.mac.macPackage.triple = "x86_64-apple-darwin"; }, /must package the aarch64-apple-darwin/],
    [(c) => { c.targets.mac.package = []; }, /no prePackage\/package hook scripts/],
    [(c) => { c.targets.mac.sign.prePackageFiles = [{ file: macApp }]; }, /name src-tauri\/entitlements\.plist once/],
    [(c) => { c.targets.mac.updater.artifacts = []; }, /macOS updater artifact/],
    [(c) => { c.targets.mac.installer.artifacts[0].versionedKey = "editor/current/Editor.dmg"; }, /versionedKey containing/],
    [(c) => { c.releasePolicy.signing.macEntitlements = "src-tauri/absent.plist"; }, /macOS src-tauri\/absent\.plist is missing/],
  ];
  for (const [edit, message] of broken) assert.match(problems(t, edit).failures.join("\n"), message);
});

test("each Tauri config signing rule fails the release", (t) => {
  const failures = (root) => problems(t, () => {}, root).failures.join("\n");
  assert.match(failures(appRoot(t, {})), /updater pubkey is missing/);
  assert.match(failures(appRoot(t, { pubkey: "key" }, { macOS: { ...macOS, signingIdentity: "-" } })), /Developer ID Application identity/);
  assert.match(failures(appRoot(t, { pubkey: "key" }, { macOS: { ...macOS, entitlements: undefined } })), /development signing reads it/);
  const dead = appRoot(t, { pubkey: "key" }, { windows: { nsis: { ...nsis, installerHooks: "hooks.nsh" } } });
  writeFileSync(path.join(dead, "src-tauri", "hooks.nsh"), "; inert source compatibility\n");
  assert.match(failures(dead), /dead upstream Tauri/);
  const unreadable = appRoot(t);
  writeFileSync(path.join(unreadable, "src-tauri", "tauri.conf.json"), "{");
  assert.match(failures(unreadable), /tauri\.conf\.json is not readable JSON/);
});

test("a missing or undeclared NSIS template or hooks file fails the release", (t) => {
  const failures = (windows) => problems(t, () => {}, appRoot(t, { pubkey: "key" }, { windows })).failures.join("\n");
  assert.match(failures({ nsis: { template: "absent.nsi" } }), /template or hooks file is missing: absent\.nsi/);
  assert.match(failures({ nsis: { ...nsis, installerHooks: "absent.nsh" } }), /template or hooks file is missing: absent\.nsh/);
  assert.match(failures({}), /declares no bundle\.windows\.nsis\.template/);
  assert.equal(failures({ nsis: { template: "../node_modules/@rightkit/release/templates/nsis-in-place-upgrade.nsi" } }), "", "a shipped template counts before the app's packages are installed");
});

test("a QA policy that would check nothing fails the release", (t) => {
  const failures = (edit) => problems(t, edit).failures.join("\n");
  assert.match(failures((c) => { c.releasePolicy.qa.installKind = {}; }), /installKind names no system/);
  assert.match(failures((c) => { delete c.development.targets.mac; }), /installKind\.mac has no development\.targets\.mac/);
  assert.match(failures((c) => { c.releasePolicy.qa.installKind = { windows: "tauri-authenticode" }; }), /windows is not a known setting/);
  assert.match(failures((c) => { c.releasePolicy.qa.installKind = { win: "" }; }), /system without a kind/);
  assert.match(failures((c) => { delete c.releasePolicy.qa.distMarkers; }), /distMarkers is missing/);
  assert.match(failures((c) => { c.releasePolicy.qa.distMarkers = []; }), /distMarkers is missing/);
});

test("a sidecar that is not staged for this host warns", (t) => {
  const result = problems(t, (c) => { c.sidecars = [{ dest: "src-tauri/resources/engine.exe", platforms: ["win"] }, { dest: "src-tauri/resources/engine", platforms: ["mac"] }]; });
  assert.deepEqual(result.failures, []);
  assert.equal(result.warnings.length, 1);
  assert.match(result.warnings[0], /engine\.exe is not staged/);
});

test("a payload-only config takes one install kind for every development target", (t) => {
  const payload = (kind) => releasePolicyProblems({
    config: { releasePolicy: { qa: { installKind: "payload-root" } }, development: { targets: { win: { build: [["cargo", "build"]], install: { kind } } } } },
    appRoot: appRoot(t),
  }).failures;
  assert.deepEqual(payload("payload-root"), []);
  assert.match(payload("tauri-authenticode").join("\n"), /install\.kind must be payload-root/);
});

test("the Windows triple follows the host architecture, on any system", () => {
  assert.equal(windowsTargetTriple("x64"), "x86_64-pc-windows-msvc");
  assert.equal(windowsTargetTriple("arm64"), "aarch64-pc-windows-msvc");
  assert.throws(() => windowsTargetTriple("ia32"), /no host Rust target/);
});

test("release preflight reports the policy, on every platform", async (t) => {
  const root = appRoot(t);
  const config = { app: "editor", version: "1.2.3", releasePolicy: { qa: { installKind: "payload-root" } } };
  const checks = await collectReleasePreflight({ config, appRoot: root, repoRoot: root, platform: "linux" });
  assert.equal(checks.find((check) => check.name === "release-policy")?.status, "fail");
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

// The `rk-sign-uninstaller` block of the shipped template, built for real with makensis: a stand-in signer named through the
// release's own variables marks the uninstaller, and the mark is read back out of the finished installer. Windows only.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { inspectNsisContents, resolveSevenZip } from "./nsis-payload.mjs";
import { deriveInPlaceUpgradeTemplate } from "./nsis-upgrade-template.mjs";
import { uninstallerSigningEnv } from "./sign-windows.mjs";
import { signedUninstallerCount, signUninstaller, uninstallerRecordFor } from "./sign-uninstaller.mjs";

const template = readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replaceAll("\r\n", "\n");
const block = template.slice(template.indexOf("; >>> rk-sign-uninstaller"), template.indexOf("; <<< rk-sign-uninstaller"));
const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe"].find((file) => file && existsSync(file));
let sevenZip;
try { sevenZip = resolveSevenZip(); } catch { sevenZip = null; }
const skip = (process.platform !== "win32" && "not run: an NSIS uninstaller is built only on Windows here") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)") || (!sevenZip && "not run: no 7-Zip");

const check = (file) => { if (!readFileSync(file).includes("RK-TEST-SIGNED")) throw new Error("No signature found"); };

function build(root, env, signer, head = []) {
  const script = path.join(root, "setup.nsi");
  const installer = path.join(root, "setup.exe");
  writeFileSync(path.join(root, "sign.mjs"), signer);
  writeFileSync(script, `\uFEFF${["Unicode true", "RequestExecutionLevel user", `OutFile "${installer}"`, 'Name "Demo"', '!define UNINSTALLERSIGNCOMMAND ""', block, ...head,
    "Section", 'WriteUninstaller "$INSTDIR\\uninstall.exe"', "SectionEnd", 'Section "Uninstall"', "SectionEnd", ""].join("\n")}`);
  const made = spawnSync(makensis, ["/V2", script], { encoding: "utf8", env: { ...process.env, ...env } });
  return { installer, status: made.status, output: `${made.stdout}\n${made.stderr}` };
}
const signed = (root) => ({ ...uninstallerSigningEnv(), RIGHT_RELEASE_SIGN_WINDOWS: path.join(root, "sign.mjs") });
const MARK = 'import { appendFileSync } from "node:fs";\nappendFileSync(process.argv[2], "RK-TEST-SIGNED");\n';
const inRoot = (run) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-nsis-sign-"));
  try { run(root); } finally { rmSync(root, { recursive: true, force: true }); }
};

test("with the release's variables the uninstaller is signed, and the finished check reads it back", { skip }, () => inRoot((root) => {
  const made = build(root, signed(root), MARK);
  assert.equal(made.status, 0, made.output);
  assert.equal(inspectNsisContents(made.installer, { isSigned: () => true, checkUninstaller: check, requireUninstaller: true, log: () => {} }).members, 1);
}));

test("without them the uninstaller is unsigned and the finished check refuses the installer", { skip }, () => inRoot((root) => {
  const made = build(root, { RIGHT_RELEASE_SIGN_UNINSTALLER: undefined }, MARK);
  assert.equal(made.status, 0, made.output);
  assert.throws(() => inspectNsisContents(made.installer, { isSigned: () => true, checkUninstaller: check, log: () => {} }), /not signed by this release/);
}));

// Every installer an app really ships has these pages, and 7-Zip 24.08 does not list the uninstaller of one (BadCmd=13): rc.43 refused
// every Windows package, and the installers above, which have no page, did not show it.
const PAGES = ["!include MUI2.nsh", "!insertmacro MUI_PAGE_WELCOME", "!insertmacro MUI_PAGE_INSTFILES", '!insertmacro MUI_LANGUAGE "English"'];
test("an installer with a welcome page passes when its uninstaller was signed as it was built, and only then", { skip }, () => inRoot((root) => {
  // The signer makensis runs is the release's own wrapper, with only the signing itself stood in for.
  const env = signed(root);
  const wrapper = new URL("./sign-uninstaller.mjs", import.meta.url).href;
  const made = build(root, env, `import { appendFileSync } from "node:fs";\nimport { signUninstaller } from "${wrapper}";\nprocess.exit(signUninstaller(process.argv.slice(2), { sign: ([file]) => { appendFileSync(file, "RK-TEST-SIGNED"); return 0; } }));\n`, PAGES);
  assert.equal(made.status, 0, made.output);
  assert.equal(signedUninstallerCount(env), 1);
  const inspect = (uninstallerSignedAtBuild) => inspectNsisContents(made.installer, { isSigned: () => true, checkUninstaller: check, requireUninstaller: true, uninstallerSignedAtBuild, log: () => {} });
  inspect(true);
  assert.throws(() => inspect(false), /holds no uninstall\.exe/);
}));
test("a signing that fails records nothing, and the release names a signer that records", () => inRoot((root) => {
  const env = uninstallerSigningEnv();
  assert.equal(signUninstaller(["x.tmp"], { sign: () => 1, env }), 1);
  assert.equal(signedUninstallerCount(env), 0);
  assert.ok(env.RIGHT_RELEASE_SIGN_WINDOWS.endsWith("sign-uninstaller.mjs") && existsSync(env.RIGHT_RELEASE_SIGN_WINDOWS));
  assert.notEqual(uninstallerSigningEnv().RIGHT_RELEASE_UNINSTALLER_PROOF, env.RIGHT_RELEASE_UNINSTALLER_PROOF, "a record is for one release");
}));
// A record names no installer: one built twice (a retry) would vouch for another that was never signed.
test("the signing record proves one installer only", () => inRoot(() => {
  const env = uninstallerSigningEnv();
  assert.equal(uninstallerRecordFor(["a.exe"], env).signed, false);
  signUninstaller(["a.tmp"], { sign: () => 0, env });
  signUninstaller(["a.tmp"], { sign: () => 0, env });
  assert.equal(uninstallerRecordFor(["a.exe"], env).signed, true);
  const two = uninstallerRecordFor(["a.exe", "b.exe"], env);
  assert.equal(two.signed, false, "two records from one installer passed another");
  assert.match(two.why, /2 installers/);
  rmSync(env.RIGHT_RELEASE_UNINSTALLER_PROOF, { force: true });
}));
test("a signer that fails stops the installer build", { skip }, () => inRoot((root) => {
  const made = build(root, signed(root), "process.exit(1);\n");
  assert.notEqual(made.status, 0, made.output);
  assert.ok(!existsSync(made.installer));
}));

test("a template derived from the stock one carries the same signing block", () => {
  const stock = [
    "!include MUI2.nsh",
    '!if "${UNINSTALLERSIGNCOMMAND}" != ""',
    "  !uninstfinalize '${UNINSTALLERSIGNCOMMAND}'",
    "!endif",
    "Function PageReinstall",
    '  nsis_tauri_utils::SemverCompare "${VERSION}" $R0',
    "  Pop $R0",
    "FunctionEnd",
  ].join("\n");
  const derived = deriveInPlaceUpgradeTemplate(stock);
  assert.ok(derived.includes(block.trimEnd()), derived);
  assert.equal(derived.split("!uninstfinalize").length - 1, 2);
  assert.throws(() => deriveInPlaceUpgradeTemplate(stock.replace("!uninstfinalize", "; gone")), /no uninstaller signing lines/);
});

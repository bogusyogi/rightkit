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

const template = readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replaceAll("\r\n", "\n");
const block = template.slice(template.indexOf("; >>> rk-sign-uninstaller"), template.indexOf("; <<< rk-sign-uninstaller"));
const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe"].find((file) => file && existsSync(file));
let sevenZip;
try { sevenZip = resolveSevenZip(); } catch { sevenZip = null; }
const skip = (process.platform !== "win32" && "not run: an NSIS uninstaller is built only on Windows here") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)") || (!sevenZip && "not run: no 7-Zip");

const check = (file) => { if (!readFileSync(file).includes("RK-TEST-SIGNED")) throw new Error("No signature found"); };

function build(root, env, signer) {
  const script = path.join(root, "setup.nsi");
  const installer = path.join(root, "setup.exe");
  writeFileSync(path.join(root, "sign.mjs"), signer);
  writeFileSync(script, `\uFEFF${["Unicode true", "RequestExecutionLevel user", `OutFile "${installer}"`, 'Name "Demo"', '!define UNINSTALLERSIGNCOMMAND ""', block,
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

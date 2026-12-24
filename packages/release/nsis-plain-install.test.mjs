// templates/nsis-app-hooks.nsh run for real: stage, swap, refusal of an older build and an uninstall.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const include = fileURLToPath(new URL("./templates/nsis-app-hooks.nsh", import.meta.url));
const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe"].find((file) => file && fs.existsSync(file));
const skip = (process.platform !== "win32" && "not run: an NSIS installer runs only on Windows") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)");
const KEY = "Software\\RightKitTest\\PerUserInstall";

function build(root, version, required = "demo.exe") {
  const dir = path.join(root, `v${version}`);
  const payload = path.join(dir, "payload");
  fs.mkdirSync(payload, { recursive: true });
  for (const name of ["demo.exe", "cli.exe"]) fs.writeFileSync(path.join(payload, name), `${name} ${version}`);
  const installer = path.join(dir, "setup.exe");
  const nsi = path.join(dir, "setup.nsi");
  fs.writeFileSync(nsi, `\uFEFF${[
    "Unicode true", "RequestExecutionLevel user", `!include "${include}"`, `OutFile "${installer}"`, "Name \"Demo\"",
    "!insertmacro RK_DEFINE_RESTART_STOPPED \"demo.exe\"",
    "Section",
    `!insertmacro RK_BEGIN_PER_USER_INSTALL "RkPerUserTestLock" "demo.exe" "${KEY}" "${version}.0.0" "RK_TEST_RESTART" refused refused`,
    `!insertmacro RK_STAGE_PAYLOAD "${payload}" failed`,
    `!insertmacro RK_REQUIRE_STAGED "${required}" failed`,
    "!insertmacro RK_STOP_INSTALLED \"demo.exe\" \"RkPerUserTestWindow\" failed",
    "!insertmacro RK_SWAP_STAGED \"demo.exe\" \"cli.exe\" failed failed",
    "Goto swapped",
    "failed:", "!insertmacro RK_DISCARD_STAGED", "Abort",
    "refused:", "Abort",
    "swapped:", "SetOutPath $INSTDIR", "WriteUninstaller \"$INSTDIR\\Uninstall.exe\"",
    `WriteRegStr HKCU "${KEY}" "DisplayVersion" "${version}.0.0"`,
    "SectionEnd",
    "Section \"Uninstall\"",
    "Delete \"$INSTDIR\\demo.exe\"", "Delete \"$INSTDIR\\cli.exe\"",
    "!insertmacro RK_REMOVE_INSTALL_FOLDER \"demo.exe\" \"cli.exe\"",
    `DeleteRegKey HKCU "${KEY}"`,
    "SectionEnd", "",
  ].join("\n")}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
  return installer;
}
const install = (installer, target) => spawnSync(installer, ["/S", `/D=${target}`], { windowsVerbatimArguments: true, timeout: 120000 }).status;
const read = (file) => fs.readFileSync(file, "utf8");

test("a complete payload replaces the install; a partial or older one does not; uninstall keeps user files", { skip }, () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-per-user-"));
  const target = path.join(root, "installed");
  const demo = path.join(target, "demo.exe");
  try {
    assert.equal(install(build(root, 2), target), 0);
    assert.equal(install(build(root, 3, "absent.dll"), target), 2);
    assert.equal(read(demo), "demo.exe 2");
    assert.ok(!fs.existsSync(`${target}.new`));
    assert.equal(install(build(root, 1), target), 2);
    assert.equal(read(demo), "demo.exe 2");
    assert.equal(install(build(root, 4), target), 0);
    assert.equal(read(demo), "demo.exe 4");
    assert.equal(read(path.join(`${target}.nsis-previous`, "demo.exe")), "demo.exe 2");
    fs.writeFileSync(path.join(target, "user.txt"), "mine");
    assert.equal(spawnSync(path.join(target, "Uninstall.exe"), ["/S", `_?=${target}`], { windowsVerbatimArguments: true, timeout: 120000 }).status, 0);
    assert.ok(!fs.existsSync(demo));
    assert.equal(read(path.join(target, "user.txt")), "mine");
    assert.ok(!fs.existsSync(`${target}.nsis-previous`));
  } finally {
    spawnSync("reg.exe", ["delete", `HKCU\\${KEY}`, "/f"]);
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 });
  }
});

test("an update over a plain folder with no .rk-files keeps the data and the old copy", { skip }, () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-per-user-"));
  const target = path.join(root, "installed");
  try {
    fs.mkdirSync(path.join(target, "logs"), { recursive: true });
    for (const name of ["demo.exe", "cli.exe"]) fs.writeFileSync(path.join(target, name), `${name} 1`);
    fs.writeFileSync(path.join(target, "logs", "events.jsonl"), "mine");
    assert.equal(install(build(root, 2), target), 0);
    assert.equal(read(path.join(target, "demo.exe")), "demo.exe 2");
    assert.equal(read(path.join(target, "logs", "events.jsonl")), "mine");
    assert.equal(read(path.join(`${target}.nsis-previous`, "demo.exe")), "demo.exe 1");
    assert.match(read(path.join(target, ".rk-files")), /demo\.exe/);
  } finally {
    spawnSync("reg.exe", ["delete", `HKCU\\${KEY}`, "/f"]);
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 });
  }
});

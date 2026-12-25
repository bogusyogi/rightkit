// The uninstall of templates/nsis-in-place-upgrade.nsi and RK_APPEND_USER_PATH, run for real: an uninstaller is built
// from the template's own marked blocks with makensis, with Tauri's shortcut and association macros stubbed out, and
// run silently on a temp folder. Every registry key, shortcut and data folder has a name of its own and is removed
// afterwards; the user's PATH is never touched. Windows only; RK_MAKENSIS names makensis.exe when Tauri's copy is absent.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8").replace(/\r\n/g, "\n");
const template = read("./templates/nsis-in-place-upgrade.nsi");
const appHooks = fileURLToPath(new URL("./templates/nsis-app-hooks.nsh", import.meta.url));
const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe"].find((file) => file && fs.existsSync(file));
const skip = (process.platform !== "win32" && "not run: an NSIS uninstaller runs only on Windows") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)");

const block = (name) => {
  const found = new RegExp(`; >>> ${name}[^\\n]*\\n([\\s\\S]*?); <<< ${name}`).exec(template);
  assert.ok(found, `the template has no ${name} block`);
  return found[1];
};

const REQUIRED = "engine\\engine.exe";

// The handlebars constructs of the uninstall section: an app with one resource and no associations or schemes.
function renderUninstall(text) {
  return text
    .replace(/\{\{#each file_associations[^}]*\}\}[\s\S]*?\{\{\/each\}\}\s*\{\{\/each\}\}/g, "")
    .replace(/\{\{#each deep_link_protocols[^}]*\}\}[\s\S]*?\{\{\/each\}\}/g, "")
    .replace(/\{\{#each binaries\}\}[\s\S]*?\{\{\/each\}\}/g, "")
    .replace(/\{\{#each resources\}\}([\s\S]*?)\{\{\/each\}\}/g, (_all, body) => body.replaceAll("\\\\{{this.[1]}}", `\\${REQUIRED}`))
    .replace(/\{\{#each resources_ancestors\}\}([\s\S]*?)\{\{\/each\}\}/g, (_all, body) => body.replaceAll("\\\\{{this}}", "\\engine"));
}

function compile(nsi, script) {
  fs.writeFileSync(nsi, `\uFEFF${script}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
}

const reg = (...args) => spawnSync("reg", args, { encoding: "utf8" });
const run = (exe, args) => spawnSync(exe, args, { windowsVerbatimArguments: true, timeout: 120000 }).status;

/** An installed folder and its uninstaller. `switches` are the app's; `ticked` stands for the "delete app data" box. */
function installed(t, { switches = [], ticked = false } = {}) {
  const id = `RkTest${randomBytes(6).toString("hex")}`;
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-uninstall-"));
  const target = path.join(root, "installed");
  const data = path.join(process.env.APPDATA, `test.rightkit.${id}`);
  const uninstallKey = `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${id}`;
  const places = path.join(root, "places");
  let shortcuts = [];
  t.after(() => {
    for (const file of shortcuts) fs.rmSync(file, { force: true });
    fs.rmSync(data, { recursive: true, force: true });
    reg("delete", uninstallKey, "/f");
    reg("delete", `HKCU\\Software\\${id}-maker`, "/f");
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 });
  });
  const payload = path.join(root, "payload");
  fs.writeFileSync(payload, "program");
  const setup = path.join(root, "setup.exe");
  compile(path.join(root, "setup.nsi"), [
    "Unicode true", "RequestExecutionLevel user", "!include LogicLib.nsh", "!include FileFunc.nsh",
    `OutFile "${setup}"`, "Name \"Demo\"",
    `!define PRODUCTNAME "${id}"`, `!define MANUFACTURER "${id}-maker"`, "!define MAINBINARYNAME \"demo\"", "!define VERSION \"1\"",
    "!define INSTALLMODE \"currentUser\"", `!define BUNDLEID "test.rightkit.${id}"`,
    "!define UNINSTKEY \"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${PRODUCTNAME}\"",
    "!define MANUKEY \"Software\\${MANUFACTURER}\"", "!define MANUPRODUCTKEY \"${MANUKEY}\\${PRODUCTNAME}\"",
    `!include "${appHooks}"`,
    ...switches.map((name) => `!define ${name}`),
    "!define RK_REFUSE_UNINSTALL_WHILE_HELD", `!define RK_REQUIRED_FILE "${REQUIRED}"`,
    "!define RK_TEXT_UNINSTALL_STILL_RUNNING \"still running\"",
    "!macro IsShortcutTarget LNK TARGET", "Push 0", "!macroend",
    "!macro UnpinShortcut LNK", "!macroend",
    "!macro DeleteAppUserModelId", "!macroend",
    "!macro APP_UNASSOCIATE EXT NAME", "!macroend",
    "!macro MUI_STARTMENU_GETFOLDER ID FOLDER", "StrCpy ${FOLDER} \"\"", "!macroend",
    "!macro NSIS_HOOK_POSTUNINSTALL", "${If} $UpdateMode <> 1", "!insertmacro RK_REMOVE_SHORTCUTS \"${PRODUCTNAME}\"", "${EndIf}", "!macroend",
    "Var PassiveMode", "Var UpdateMode", "Var DeleteAppDataCheckboxState", "Var AppStartMenuFolder",
    block("rk-log"),
    "Section", "SetOutPath $INSTDIR",
    `File "/oname=demo.exe" "${payload}"`, "CreateDirectory \"$INSTDIR\\engine\"", `File "/oname=${REQUIRED}" "${payload}"`,
    // Both shortcuts point elsewhere, so only removal by name can take them.
    "CreateShortcut \"$DESKTOP\\${PRODUCTNAME}.lnk\" \"$SYSDIR\\notepad.exe\"",
    "CreateShortcut \"$SMPROGRAMS\\${PRODUCTNAME}.lnk\" \"$SYSDIR\\notepad.exe\"",
    "WriteRegStr HKCU \"${UNINSTKEY}\" \"DisplayName\" \"${PRODUCTNAME}\"",
    "WriteRegStr HKCU \"${MANUPRODUCTKEY}\" \"\" \"$INSTDIR\"",
    `FileOpen $0 "${places}" w`, "FileWriteUTF16LE $0 \"$DESKTOP$\\r$\\n$SMPROGRAMS$\\r$\\n\"", "FileClose $0",
    "WriteUninstaller \"$INSTDIR\\uninstall.exe\"",
    "SectionEnd",
    "Function un.onInit",
    `StrCpy $DeleteAppDataCheckboxState ${ticked ? 1 : 0}`,
    "${GetOptions} $CMDLINE \"/UPDATE\" $UpdateMode", "${IfNot} ${Errors}", "StrCpy $UpdateMode 1", "${EndIf}",
    "FunctionEnd",
    renderUninstall(block("rk-uninstall")),
    "",
  ].join("\n"));
  assert.equal(run(setup, ["/S", `/D=${target}`]), 0);
  shortcuts = fs.readFileSync(places, "utf16le").split("\r\n").filter(Boolean).map((folder) => path.join(folder, `${id}.lnk`));
  assert.equal(shortcuts.length, 2);
  for (const file of shortcuts) assert.ok(fs.existsSync(file), file);
  fs.mkdirSync(data, { recursive: true });
  fs.writeFileSync(path.join(data, "kept.txt"), "data");
  // A copy run from elsewhere with _?= finishes before it returns and can delete the installed uninstaller.
  const copy = path.join(root, "un.exe");
  fs.copyFileSync(path.join(target, "uninstall.exe"), copy);
  return {
    target,
    data,
    shortcuts,
    registered: () => reg("query", uninstallKey).status === 0,
    remembered: () => reg("query", `HKCU\\Software\\${id}-maker\\${id}`).status === 0,
    uninstall: (...args) => run(copy, ["/S", ...args, `_?=${target}`]),
  };
}

test("uninstall keeps app data for an app that asks, even with the delete box ticked", { skip }, (t) => {
  const app = installed(t, { switches: ["RK_KEEP_APP_DATA"], ticked: true });
  assert.equal(app.uninstall(), 0);
  assert.equal(fs.readFileSync(path.join(app.data, "kept.txt"), "utf8"), "data");
  assert.equal(app.registered(), false);
  assert.equal(app.remembered(), false);
  assert.equal(fs.existsSync(app.target), false, "a folder left empty is removed");
});

test("without that switch a ticked box deletes app data", { skip }, (t) => {
  const app = installed(t, { ticked: true });
  assert.equal(app.uninstall(), 0);
  assert.equal(fs.existsSync(app.data), false);
});

test("uninstall leaves a folder that holds the user's own files", { skip }, (t) => {
  const app = installed(t, { switches: ["RK_KEEP_APP_DATA"] });
  fs.writeFileSync(path.join(app.target, "user.db"), "mine");
  assert.equal(app.uninstall(), 0);
  assert.deepEqual(fs.readdirSync(app.target), ["user.db"]);
});

test("shortcuts go by name on uninstall, and stay for an update", { skip }, (t) => {
  const updated = installed(t);
  assert.equal(updated.uninstall("/UPDATE"), 0);
  for (const file of updated.shortcuts) assert.ok(fs.existsSync(file), file);
  const removed = installed(t);
  assert.equal(removed.uninstall(), 0);
  for (const file of removed.shortcuts) assert.equal(fs.existsSync(file), false, file);
});

test("a program still running from the folder refuses the uninstall of an app that is never stopped", { skip }, async (t) => {
  const app = installed(t, { switches: ["RK_KEEP_APP_DATA", "RK_NEVER_STOP_APP"] });
  const engine = path.join(app.target, "engine", "engine.exe");
  fs.copyFileSync(path.join(process.env.SystemRoot, "System32", "PING.EXE"), engine);
  const holder = spawn(engine, ["-n", "90", "127.0.0.1"], { stdio: "ignore" });
  // Listened for from the start: an exit that already happened is not announced again.
  const gone = new Promise((resolve) => holder.once("exit", resolve));
  try {
    // Running once spawned. It prints nothing: a copied system program has no message file beside it.
    await new Promise((resolve, reject) => { holder.once("spawn", resolve); holder.once("error", reject); });
    assert.equal(holder.exitCode, null, "the program runs");
    assert.equal(app.uninstall(), 2);
  } finally { holder.kill(); await gone; }
  assert.ok(fs.existsSync(path.join(app.target, "demo.exe")));
  assert.ok(fs.existsSync(path.join(app.target, "uninstall.exe")));
  assert.equal(app.registered(), true);
  for (const file of app.shortcuts) assert.ok(fs.existsSync(file), file);
});

test("the PATH entry is appended once, keeping the others, also under a folder with an apostrophe", { skip }, (t) => {
  const id = `RkTest${randomBytes(6).toString("hex")}`;
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-path-"));
  const key = `HKCU\\Software\\RightKitTest\\${id}`;
  t.after(() => {
    reg("delete", key, "/f");
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 });
  });
  // The real macro, pointed at a key of this test's own instead of the user's environment.
  const stock = read("./templates/nsis-app-hooks.nsh");
  const own = stock.replace("OpenSubKey('Environment',$$true)", () => `OpenSubKey('Software\\RightKitTest\\${id}',$$true)`);
  assert.notEqual(own, stock);
  const hooks = path.join(root, "hooks.nsh");
  fs.writeFileSync(hooks, own);
  const setup = path.join(root, "setup.exe");
  compile(path.join(root, "setup.nsi"), [
    "Unicode true", "RequestExecutionLevel user", "!include LogicLib.nsh", `OutFile "${setup}"`, "Name \"Demo\"",
    `!include "${hooks}"`,
    "Section", "!insertmacro RK_APPEND_USER_PATH \"$INSTDIR\\engine\"", "${If} $R0 != 0", "SetErrorLevel 3", "${EndIf}", "SectionEnd", "",
  ].join("\n"));
  assert.equal(reg("add", key, "/v", "Path", "/t", "REG_EXPAND_SZ", "/d", "%SystemRoot%;C:\\keep", "/f").status, 0);
  const target = path.join(root, "O'Brien");
  for (let pass = 0; pass < 2; pass += 1) {
    assert.equal(run(setup, ["/S", `/D=${target}`]), 0);
    const value = /Path\s+REG_EXPAND_SZ\s+([^\r\n]+)/.exec(reg("query", key, "/v", "Path").stdout)?.[1];
    assert.equal(value, `%SystemRoot%;C:\\keep;${target}\\engine`);
  }
});

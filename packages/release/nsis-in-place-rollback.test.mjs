// The upgrade and rollback of templates/nsis-in-place-upgrade.nsi, run for real: an installer is built from the template's own
// marked blocks with makensis (Tauri's plugin only for the hooks of an app with open documents), installed silently into a temp folder and upgraded under a locked helper,
// an unwritable file and a killed installer's leftover. Windows only; RK_MAKENSIS names makensis.exe when Tauri's copy is absent.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const template = fs.readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe"].find((file) => file && fs.existsSync(file));
const skip = (process.platform !== "win32" && "not run: an NSIS installer runs only on Windows") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)");

const block = (name) => {
  const found = new RegExp(`; >>> ${name}[^\\n]*\\n([\\s\\S]*?); <<< ${name}`).exec(template);
  assert.ok(found, `the template has no ${name} block`);
  return found[1];
};
// The only handlebars constructs the blocks use.
function render(text, { dirs, resources, binaries }) {
  const each = (source, name, items, fill) => source.replace(new RegExp(`\\{\\{#each ${name}\\}\\}([\\s\\S]*?)\\{\\{/each\\}\\}`, "g"), (_all, body) => items.map((item) => fill(body.replaceAll("\\\\{{", "\\{{"), item)).join(""));
  let out = each(text, "resources_dirs", dirs, (body, dir) => body.replaceAll("{{this}}", dir));
  out = each(out, "resources", resources, (body, [source, dest]) => body.replaceAll("{{this.[1]}}", dest).replaceAll("{{no-escape @key}}", source));
  return each(out, "binaries", binaries, (body, [source, dest]) => body.replaceAll("{{this}}", dest).replaceAll("{{no-escape @key}}", source));
}

const plugins = path.join(process.env.LOCALAPPDATA ?? "", "tauri", "NSIS", "Plugins", "x86-unicode", "additional");
// templates/nsis-preserve-documents.nsh as an app includes it. A file beside the install folder stands for what a silent install never does
// itself: "closed-for-setup" for an app that was asked to close, "is-an-update" for the updater's flag.
const documentHooks = {
  before: [
    `!addplugindir /x86-unicode "${plugins}"`, "!define INSTALLMODE \"currentUser\"", "Var UpdateMode", "!define RK_MAIN_EXE \"demo.exe\"",
    ...["PRESERVING", "PRESERVE_FAILED", "CLOSE_APP", "FILE_IN_USE"].map((name) => `!define RK_TEXT_${name} "${name}"`),
    `!include "${fileURLToPath(new URL("./templates/nsis-preserve-documents.nsh", import.meta.url))}"`,
  ],
  start: ["${If} ${FileExists} \"$INSTDIR\\..\\closed-for-setup\"", "StrCpy $RkSetupResume 1", "${EndIf}", "${If} ${FileExists} \"$INSTDIR\\..\\is-an-update\"", "StrCpy $UpdateMode 1", "${EndIf}",
    // The template's section calls the running-app gate, which these hooks replace, before it installs any file.
    "!insertmacro CheckIfAppIsRunning \"$INSTDIR\\${MAINBINARYNAME}.exe\" \"${PRODUCTNAME}\""],
  end: ["!insertmacro NSIS_HOOK_POSTINSTALL"],
  uninstall: ["!insertmacro CheckIfAppIsRunning \"\" \"\""],
};
// An app's own step after a failure: it copies the main program it finds beside the folder.
const copyHooks = { before: ["!macro NSIS_HOOK_INSTALLFAILED", "CopyFiles /SILENT \"$INSTDIR\\demo.exe\" \"$INSTDIR\\..\\seen-by-the-app\"", "!macroend"], start: [], end: [], uninstall: [] };

/** An installer of `files` ({ "<path under the install folder>": text }); demo.exe is the main program, helper.exe an external binary. */
function build(root, version, files, hooks = copyHooks) {
  const dir = path.join(root, `v${version}`);
  const source = (rel) => path.join(dir, "payload", ...rel.split("\\"));
  for (const [rel, text] of Object.entries(files)) { fs.mkdirSync(path.dirname(source(rel)), { recursive: true }); fs.writeFileSync(source(rel), text); }
  const resources = Object.keys(files).filter((rel) => rel !== "demo.exe" && rel !== "helper.exe").map((rel) => [source(rel), rel]);
  const values = { dirs: [...new Set(resources.filter(([, rel]) => rel.includes("\\")).map(([, rel]) => path.win32.dirname(rel)))], resources, binaries: [[source("helper.exe"), "helper.exe"]] };
  const installer = path.join(dir, "setup.exe");
  const script = [
    "Unicode true", "RequestExecutionLevel user", "!include LogicLib.nsh", "!include FileFunc.nsh",
    `OutFile "${installer}"`, "Name \"Demo\"",
    "!define PRODUCTNAME \"Demo\"", "!define MAINBINARYNAME \"demo\"", `!define MAINBINARYSRCPATH "${source("demo.exe")}"`,
    "!macro CheckIfAppIsRunning A B", "!macroend",
    ...hooks.before,
    render(block("rk-rollback-functions"), values),
    "Section Install", "SetOutPath $INSTDIR", ...hooks.start, render(block("rk-install-files"), values),
    // Stands for the registry and uninstall data, which the template writes after this point.
    "FileOpen $0 \"$INSTDIR\\installed-version\" w", `FileWrite $0 "${version}"`, "FileClose $0", ...hooks.end, "SectionEnd",
    "Section Uninstall", ...hooks.uninstall, "SectionEnd", "",
  ].join("\n");
  compile(path.join(dir, "setup.nsi"), script);
  return installer;
}
function compile(nsi, script) {
  fs.writeFileSync(nsi, `\uFEFF${script}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
}
/** A program that writes `version` to "started" beside the install folder, and runs on while "stay" is there. */
function program(root, version) {
  const file = path.join(root, `program${version}.exe`);
  compile(`${file}.nsi`, ["Unicode true", "RequestExecutionLevel user", "SilentInstall silent", `OutFile "${file}"`, "Section",
    "FileOpen $0 \"$EXEDIR\\..\\started\" w", `FileWrite $0 "${version}"`, "FileClose $0",
    "wait:", "Sleep 100", "IfFileExists \"$EXEDIR\\..\\stay\" wait", "SectionEnd", ""].join("\n"));
  return fs.readFileSync(file);
}
const install = (installer, target) => spawnSync(installer, ["/S", `/D=${target}`], { windowsVerbatimArguments: true, timeout: 120000 }).status;
const read = (target) => Object.fromEntries(fs.readdirSync(target, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => path.join(entry.parentPath, entry.name)).filter((file) => !/uninstall\.exe$/i.test(file)).map((file) => [path.relative(target, file), fs.readFileSync(file, "utf8")]));

const V1 = { "demo.exe": "demo 1", "helper.exe": "helper 1", "runtime\\model.bin": "model 1" };
const V2 = { "demo.exe": "demo 2", "helper.exe": "helper 2", "runtime\\model.bin": "model 2", "added\\new.txt": "new 2" };

const text = (files) => Object.fromEntries(Object.entries(files).map(([rel, content]) => [rel, content.toString()]));

function scene(body, hooks = copyHooks) {
  return async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-rollback-"));
    try {
      const target = path.join(root, "installed");
      const [v1, v2] = hooks === copyHooks ? [V1, V2] : [{ ...V1, "demo.exe": program(root, 1) }, { ...V2, "demo.exe": program(root, 2) }];
      const [first, second] = [build(root, 1, v1, hooks), build(root, 2, v2, hooks)];
      assert.equal(install(first, target), 0);
      const before = read(target);
      assert.deepEqual(before, { ...text(v1), "installed-version": "1" });
      await body({ target, second, before, after: { ...text(v2), "installed-version": "2" } });
    } finally { fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 }); } // a program just started may still hold its file
  };
}

test("an upgrade replaces every file and leaves no backup", { skip }, scene(({ target, second }) => {
  assert.equal(install(second, target), 0);
  assert.deepEqual(read(target), { ...V2, "installed-version": "2" });
  assert.equal(fs.existsSync(path.join(target, ".rk-install-backup")), false);
}));

/** Runs `body` while another process holds `file` open and shares it as `share` says. */
async function held(file, share, body) {
  const holder = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `$h = [IO.File]::Open('${file}', 'Open', 'Read', '${share}'); 'held'; Start-Sleep -Seconds 60`], { stdio: ["ignore", "pipe", "inherit"] });
  try {
    await new Promise((resolve, reject) => { holder.stdout.once("data", resolve); holder.once("exit", () => reject(new Error("the lock holder ended"))); });
    body();
  } finally { const gone = new Promise((resolve) => holder.once("exit", resolve)); holder.kill(); await gone; }
}

test("a locked helper stops the upgrade with nothing changed", { skip }, scene(async ({ target, second, before }) => {
  // As Windows holds a running program: it can be renamed and not written, so only the check before the first change sees it.
  await held(path.join(target, "helper.exe"), "Read, Delete", () => {
    assert.equal(install(second, target), 2);
    assert.equal(fs.existsSync(path.join(target, ".rk-install-backup")), false);
  });
  assert.deepEqual(read(target), before);
}));

test("a file that cannot be written puts every previous file back and removes the added ones", { skip }, scene(({ target, second, before }) => {
  // A file where the new version needs a folder.
  fs.writeFileSync(path.join(target, "added"), "not a folder");
  assert.equal(install(second, target), 2);
  assert.deepEqual(read(target), { ...before, added: "not a folder" });
  assert.equal(fs.existsSync(path.join(target, ".rk-install-backup")), false);
  assert.equal(fs.readFileSync(path.join(target, "..", "seen-by-the-app"), "utf8"), "demo 1", "the app's own step runs after the previous files are back");
}));

test("what a killed installer left aside is put back before the next run does anything", { skip }, scene(({ target, second }) => {
  const backup = path.join(target, ".rk-install-backup");
  fs.mkdirSync(path.join(backup, "files"), { recursive: true });
  fs.renameSync(path.join(target, "demo.exe"), path.join(backup, "files", "demo.exe"));
  fs.writeFileSync(path.join(target, "demo.exe"), "half written");
  // The killed version also carried a file of its own, and set aside one that this version does not have.
  fs.writeFileSync(path.join(target, "killed.txt"), "of the killed version");
  fs.writeFileSync(path.join(backup, "files", "kept.txt"), "of the installed version");
  fs.writeFileSync(path.join(backup, "journal"), Buffer.from("M demo.exe\r\nA killed.txt\r\nM kept.txt\r\n", "utf16le"));
  assert.equal(install(second, target), 0);
  assert.deepEqual(read(target), { ...V2, "kept.txt": "of the installed version", "installed-version": "2" });
}));

test("a leftover backup without a journal is removed, never restored over the installed files", { skip }, scene(({ target, second }) => {
  const stale = path.join(target, ".rk-install-backup", "files");
  fs.mkdirSync(stale, { recursive: true });
  fs.writeFileSync(path.join(stale, "demo.exe"), "demo 0");
  assert.equal(install(second, target), 0);
  assert.deepEqual(read(target), { ...V2, "installed-version": "2" });
}));

// templates/nsis-preserve-documents.nsh in the shipped template: one rollback, the template's, and the app started again after it.
const documents = { skip: skip || (!fs.existsSync(path.join(plugins, "nsis_tauri_utils.dll")) && "not run: no nsis_tauri_utils.dll of Tauri's") };
const mark = (target, name) => path.join(target, "..", name);
async function started(target) {
  for (let i = 0; i < 100; i++) {
    const said = fs.existsSync(mark(target, "started")) && fs.readFileSync(mark(target, "started"), "utf8");
    if (said) return said;
    await sleep(100);
  }
  return "";
}

test("an app that was closed for setup is started again, as it was, when the install fails", documents, scene(async ({ target, second, before }) => {
  fs.writeFileSync(mark(target, "closed-for-setup"), "");
  fs.writeFileSync(path.join(target, "added"), "not a folder");
  assert.equal(install(second, target), 2);
  assert.equal(await started(target), "1");
  assert.deepEqual(read(target), { ...before, added: "not a folder" });
}, documentHooks));

test("an update of an app with open documents leaves no backup and starts the new version", documents, scene(async ({ target, second, after }) => {
  fs.writeFileSync(mark(target, "is-an-update"), "");
  fs.chmodSync(path.join(target, "demo.exe"), 0o444); // a read-only program file is replaced too, not taken for a locked one
  assert.equal(install(second, target), 0);
  assert.equal(await started(target), "2");
  assert.deepEqual(read(target), after);
}, documentHooks));

test("a silent install neither asks nor ends a running app: it changes nothing and exits 32", documents, scene(async ({ target, second, before }) => {
  fs.writeFileSync(mark(target, "stay"), "");
  const app = spawn(path.join(target, "demo.exe"), { stdio: "ignore" });
  const gone = new Promise((resolve) => app.once("exit", resolve));
  try {
    assert.equal(await started(target), "1");
    assert.equal(install(second, target), 32);
    assert.equal(app.exitCode, null, "the app still runs");
  } finally { fs.rmSync(mark(target, "stay")); await gone; }
  assert.deepEqual(read(target), before);
}, documentHooks));

test("a program file that stays locked ends a silent install with 32 and nothing changed", documents, scene(async ({ target, second, before }) => {
  // It can be renamed and not written, which the template's own check would refuse later, with 2 and no chance to retry.
  await held(path.join(target, "demo.exe"), "Read, Delete", () => assert.equal(install(second, target), 32));
  assert.deepEqual(read(target), before);
}, documentHooks));

test("an app is not started again while files of an interrupted setup cannot be put back", documents, scene(async ({ target, second }) => {
  const backup = path.join(target, ".rk-install-backup");
  fs.mkdirSync(path.join(backup, "files"), { recursive: true });
  fs.writeFileSync(path.join(backup, "files", "helper.exe"), "helper 0");
  fs.writeFileSync(path.join(backup, "journal"), Buffer.from("M helper.exe\r\n", "utf16le"));
  fs.writeFileSync(mark(target, "closed-for-setup"), "");
  await held(path.join(target, "helper.exe"), "Read", () => assert.equal(install(second, target), 2));
  assert.equal(await started(target), "");
}, documentHooks));

test("an app is started again when only an old leftover, no file of its own, is in the way", documents, scene(async ({ target, second, before }) => {
  const stale = path.join(target, ".rk-install-backup", "files", "helper.exe");
  fs.mkdirSync(path.dirname(stale), { recursive: true });
  fs.writeFileSync(stale, "helper 0");
  fs.writeFileSync(mark(target, "closed-for-setup"), "");
  await held(stale, "Read", () => assert.equal(install(second, target), 2));
  assert.equal(await started(target), "1");
  fs.rmSync(path.join(target, ".rk-install-backup"), { recursive: true });
  assert.deepEqual(read(target), before);
}, documentHooks));

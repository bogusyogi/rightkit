// The upgrade and rollback of templates/nsis-in-place-upgrade.nsi, run for real: an installer is built from the template's own
// marked blocks with plain makensis (no Tauri plugin), installed silently into a temp folder and upgraded under a locked helper,
// an unwritable file and a killed installer's leftover. Windows only; RK_MAKENSIS names makensis.exe when Tauri's copy is absent.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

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

/** An installer of `files` ({ "<path under the install folder>": text }); demo.exe is the main program, helper.exe an external binary. */
function build(root, version, files) {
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
    // An app's own step after a failure: it copies the main program it finds beside the folder.
    "!macro NSIS_HOOK_INSTALLFAILED", "CopyFiles /SILENT \"$INSTDIR\\demo.exe\" \"$INSTDIR\\..\\seen-by-the-app\"", "!macroend",
    render(block("rk-rollback-functions"), values),
    "Section Install", "SetOutPath $INSTDIR", render(block("rk-install-files"), values),
    // Stands for the registry and uninstall data, which the template writes after this point.
    "FileOpen $0 \"$INSTDIR\\installed-version\" w", `FileWrite $0 "${version}"`, "FileClose $0", "SectionEnd",
    "Section Uninstall", "SectionEnd", "",
  ].join("\n");
  const nsi = path.join(dir, "setup.nsi");
  fs.writeFileSync(nsi, `\uFEFF${script}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
  return installer;
}
const install = (installer, target) => spawnSync(installer, ["/S", `/D=${target}`], { windowsVerbatimArguments: true, timeout: 120000 }).status;
const read = (target) => Object.fromEntries(fs.readdirSync(target, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => path.join(entry.parentPath, entry.name)).filter((file) => !/uninstall\.exe$/i.test(file)).map((file) => [path.relative(target, file), fs.readFileSync(file, "utf8")]));

const V1 = { "demo.exe": "demo 1", "helper.exe": "helper 1", "runtime\\model.bin": "model 1" };
const V2 = { "demo.exe": "demo 2", "helper.exe": "helper 2", "runtime\\model.bin": "model 2", "added\\new.txt": "new 2" };

function scene(body) {
  return async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-rollback-"));
    try {
      const target = path.join(root, "installed");
      const [first, second] = [build(root, 1, V1), build(root, 2, V2)];
      assert.equal(install(first, target), 0);
      const before = read(target);
      assert.deepEqual(before, { ...V1, "installed-version": "1" });
      await body({ target, second, before });
    } finally { fs.rmSync(root, { recursive: true, force: true }); }
  };
}

test("an upgrade replaces every file and leaves no backup", { skip }, scene(({ target, second }) => {
  assert.equal(install(second, target), 0);
  assert.deepEqual(read(target), { ...V2, "installed-version": "2" });
  assert.equal(fs.existsSync(path.join(target, ".rk-install-backup")), false);
}));

test("a locked helper stops the upgrade with nothing changed", { skip }, scene(async ({ target, second, before }) => {
  const helper = path.join(target, "helper.exe");
  // As Windows holds a running program: it can be renamed and not written, so only the check before the first change sees it.
  const holder = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `$h = [IO.File]::Open('${helper}', 'Open', 'Read', 'Read, Delete'); 'held'; Start-Sleep -Seconds 60`], { stdio: ["ignore", "pipe", "inherit"] });
  try {
    await new Promise((resolve, reject) => { holder.stdout.once("data", resolve); holder.once("exit", () => reject(new Error("the lock holder ended"))); });
    assert.equal(install(second, target), 2);
    assert.equal(fs.existsSync(path.join(target, ".rk-install-backup")), false);
  } finally { const gone = new Promise((resolve) => holder.once("exit", resolve)); holder.kill(); await gone; }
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

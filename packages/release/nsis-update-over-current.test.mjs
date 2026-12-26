// Updates, failed updates and uninstalls, run for real: an installer is built from the template's own marked blocks
// with makensis and run silently on temp folders. Every failure is a real one: a held handle, a killed installer, a
// missing file. Windows only; RK_MAKENSIS names makensis.exe when Tauri's copy is absent.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const template = fs.readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const appHooks = fileURLToPath(new URL("./templates/nsis-app-hooks.nsh", import.meta.url));
const documentHooks = fileURLToPath(new URL("./templates/nsis-preserve-documents.nsh", import.meta.url));
const tauri = process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS");
const makensis = [process.env.RK_MAKENSIS, tauri && path.join(tauri, "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe"].find((file) => file && fs.existsSync(file));
const plugins = tauri && path.join(tauri, "Plugins", "x86-unicode", "additional");
const plugin = plugins && fs.existsSync(path.join(plugins, "nsis_tauri_utils.dll"));
const skip = (process.platform !== "win32" && "not run: an NSIS installer runs only on Windows") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)");
const options = { skip, timeout: 240000 };
const documents = { skip: skip || (!plugin && "not run: no nsis_tauri_utils.dll of Tauri's"), timeout: 240000 };

const block = (name) => {
  const found = new RegExp(`; >>> ${name}[^\\n]*\\n([\\s\\S]*?); <<< ${name}`).exec(template);
  assert.ok(found, `the template has no ${name} block`);
  return found[1];
};
// The only handlebars constructs the blocks use.
function render(text, { dirs, resources, binaries }) {
  const each = (source, name, items, fill) => source.replace(new RegExp(`\\{\\{#each ${name}[^}]*\\}\\}([\\s\\S]*?)\\{\\{/each\\}\\}`, "g"), (_all, body) => items.map((item) => fill(body.replaceAll("\\\\{{", "\\{{"), item)).join(""));
  let out = text.replace(/\{\{#each file_associations[^}]*\}\}[\s\S]*?\{\{\/each\}\}\s*\{\{\/each\}\}/g, "");
  out = each(out, "deep_link_protocols", [], () => "");
  out = each(out, "resources_ancestors", dirs, (body, dir) => body.replaceAll("{{this}}", dir));
  out = each(out, "resources_dirs", dirs, (body, dir) => body.replaceAll("{{this}}", dir));
  out = each(out, "resources", resources, (body, [source, dest]) => body.replaceAll("{{this.[1]}}", dest).replaceAll("{{no-escape @key}}", source));
  return each(out, "binaries", binaries, (body, [source, dest]) => body.replaceAll("{{this}}", dest).replaceAll("{{no-escape @key}}", source));
}

const at = (folder, rel) => path.join(folder, ...rel.split("\\"));
function put(folder, rel, content) {
  fs.mkdirSync(path.dirname(at(folder, rel)), { recursive: true });
  fs.writeFileSync(at(folder, rel), content);
}
const text = (folder, rel) => fs.readFileSync(at(folder, rel), "utf8");
function compile(nsi, script) {
  fs.writeFileSync(nsi, `\uFEFF${script}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8", windowsHide: true });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
}

/** A program that appends `version` to "started" beside its folder and runs while "stay" is there. */
function program(root, version) {
  const file = path.join(root, `program${version}.exe`);
  compile(`${file}.nsi`, ["Unicode true", "RequestExecutionLevel user", "SilentInstall silent", `OutFile "${file}"`, "Section",
    "FileOpen $0 \"$EXEDIR\\..\\started\" a", "FileSeek $0 0 END", `FileWrite $0 "${version};"`, "FileClose $0",
    "wait:", "Sleep 100", "IfFileExists \"$EXEDIR\\..\\stay\" wait", "SectionEnd", ""].join("\n"));
  return fs.readFileSync(file);
}

// The app's own hook, run by the template after staging and before the swap: the real ways an install breaks there.
const FAIL = {
  // A handle on a staged file: the second move cannot be made, after the first one was.
  swap: "System::Call 'kernel32::CreateFileW(w \"$INSTDIR.new\\app.dat\", i 0x80000000, i 0, p 0, i 3, i 0, p 0) p .r9'",
  // The installer process ends on the spot: no cleanup of any kind runs.
  kill: "System::Call 'kernel32::ExitProcess(i 9)'",
};

/** An installer and its uninstaller. `files` is { "<path under the folder>": content }; MAIN.exe is the program. */
function build(root, app, { version = 1, files, fail, defines = [], required, documentsApp = false, installMode = "currentUser" } = {}) {
  const dir = path.join(root, `v${version}-${fail ?? "ok"}-${required ? "short" : "full"}-${installMode}`);
  const main = `${app.main}.exe`;
  const content = files ?? Object.fromEntries([main, "app.dat", ...app.resources, ...app.binaries].map((rel) => [rel, `${rel} ${version}`]));
  const payload = path.join(dir, "payload");
  for (const [rel, body] of Object.entries(content)) put(payload, rel, body);
  const pairs = (list) => list.map((rel) => [at(payload, rel), rel]);
  const binaries = app.binaries.filter((rel) => rel in content);
  const resources = Object.keys(content).filter((rel) => rel !== main && !binaries.includes(rel));
  const values = { dirs: [...new Set(resources.filter((rel) => rel.includes("\\")).map((rel) => rel.slice(0, rel.lastIndexOf("\\"))))], resources: pairs(resources), binaries: pairs(binaries) };
  const installer = path.join(dir, "setup.exe");
  const name = `RkTest${app.app}`;
  compile(path.join(dir, "setup.nsi"), [
    "Unicode true", "RequestExecutionLevel user", "!include LogicLib.nsh", "!include FileFunc.nsh",
    ...(plugin ? [`!addplugindir "${plugins}"`, "!define RK_SEMVER"] : []),
    `OutFile "${installer}"`, `Name "${app.app}"`,
    `!define PRODUCTNAME "${name}"`, "!define MANUFACTURER \"RightKitTest\"", `!define MAINBINARYNAME "${app.main}"`,
    `!define MAINBINARYSRCPATH "${at(payload, main)}"`, `!define VERSION "${version}.0.0"`,
    `!define INSTALLMODE "${installMode}"`, `!define BUNDLEID "test.rightkit.${app.app}"`,
    "!define UNINSTKEY \"Software\\RightKitTest\\${PRODUCTNAME}\"",
    "!define MANUKEY \"Software\\RightKitTest\\maker\"", "!define MANUPRODUCTKEY \"${MANUKEY}\\${PRODUCTNAME}\"",
    "!define RK_KEEP_APP_DATA", ...defines.map((define) => `!define ${define}`),
    ...(required ? [`!define RK_REQUIRED_FILE "${required}"`] : []),
    `!include "${appHooks}"`,
    "Var PassiveMode", "Var UpdateMode", "Var AppStartMenuFolder",
    ...(documentsApp ? [`!define RK_MAIN_EXE "${main}"`, "!define RK_TEXT_PRESERVING \"p\"", "!define RK_TEXT_PRESERVE_FAILED \"f\"", "!define RK_TEXT_CLOSE_APP \"c\"", "!define RK_TEXT_FILE_IN_USE \"u\"", `!include "${documentHooks}"`] : []),
    ...(fail ? ["!macro RK_APP_BEFORE_COPY", FAIL[fail], "!macroend"] : []),
    "!macro IsShortcutTarget LNK TARGET", "Push 0", "!macroend",
    "!macro UnpinShortcut LNK", "!macroend", "!macro DeleteAppUserModelId", "!macroend",
    "!macro APP_UNASSOCIATE EXT NAME", "!macroend",
    "!macro MUI_STARTMENU_GETFOLDER ID FOLDER", "StrCpy ${FOLDER} \"\"", "!macroend",
    block("rk-writable"), block("rk-log"), block("rk-failure-functions"), block("rk-restart"),
    "Section", "SetOutPath $INSTDIR", render(block("rk-install-files"), values), block("rk-close-folder"), "SectionEnd",
    render(block("rk-uninstall"), values), "",
  ].join("\n"));
  return installer;
}

const run = (exe, args) => spawnSync(exe, args, { windowsHide: true, windowsVerbatimArguments: true, stdio: "ignore", timeout: 150000 }).status;
const install = (installer, target) => run(installer, ["/S", `/D=${target}`]);

// Use a unique absent identity & invalid bytes. Windows must reject the Add and return its HRESULT.
// A truncated inline PowerShell command exits with a parser error (1), before it ever calls AppX.
test("sparse identity reaches AppX on long paths and returns the registration failure", options, (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-sparse-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 }));
  const name = `RkTest.${path.basename(root)}`;
  const target = path.join(root, "apps & data $1", "a".repeat(95));
  const hooks = fileURLToPath(new URL("./templates/nsis-sparse-identity.nsh", import.meta.url));
  const installer = path.join(root, "setup.exe");
  for (const logo of ["StoreLogo", "Square150x150Logo", "Square44x44Logo", "Square44x44Logo.targetsize-48_altform-unplated"]) {
    put(target, `Assets\\Test${logo}.png`, "logo");
  }
  put(target, "Identity.msix", "invalid test package");
  compile(path.join(root, "setup.nsi"), [
    "Unicode true", "RequestExecutionLevel user", "SilentInstall silent", "Var PassiveMode",
    `!include "${hooks}"`, `OutFile "${installer}"`, "Section",
    '  StrCpy $0 "skipped"',
    `  !insertmacro RK_REGISTER_SPARSE_IDENTITY "Test" "Identity.msix" "${name}" "rk-test,rk-test-helper" "failure $0" "failed"`,
    '  FileOpen $1 "$INSTDIR\\result" w', '  FileWrite $1 "$0,"',
    `  !insertmacro RK_REMOVE_SPARSE_IDENTITY "Test" "${name}"`,
    '  FileWrite $1 "$0"', '  FileClose $1', "SectionEnd", "",
  ].join("\n"));
  assert.equal(install(installer, target), 0);
  const [add, remove] = text(target, "result").split(",");
  assert.match(add, /^-?\d+$/);
  assert.ok((Number(add) >>> 0) >= 0x80000000, `expected an AppX HRESULT, got ${add}`);
  assert.equal(remove, "0", "uninstalling an absent identity succeeds");
});
// A copy run from elsewhere with _?= finishes before it returns.
function uninstall(root, target) {
  const copy = path.join(root, "un.exe");
  fs.copyFileSync(path.join(target, "uninstall.exe"), copy);
  return run(copy, ["/S", `_?=${target}`]);
}
const closed = (folder) => {
  const probe = path.join(folder, "probe");
  try { fs.writeFileSync(probe, ""); fs.rmSync(probe); return false; } catch { return true; }
};

/** A temp root for one app, removed afterwards with whatever the test left running or recorded. */
function scene(t, app) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-update-"));
  const key = `HKCU\\Software\\RightKitTest\\RkTest${app.app}`;
  spawnSync("reg", ["delete", key, "/f"]);
  t.after(async () => {
    fs.rmSync(path.join(root, "stay"), { force: true });
    await sleep(500);
    spawnSync("reg", ["delete", key, "/f"]);
    fs.rmSync(path.join(process.env.LOCALAPPDATA, `test.rightkit.${app.app}`), { recursive: true, force: true });
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 });
  });
  return { root, key, target: path.join(root, "installed") };
}

/** What today's installer left: plain files, no .rk-files, plus the user's own. */
function today(target, app, data = app.data) {
  for (const rel of [`${app.main}.exe`, "app.dat", ...app.resources, ...app.binaries, "uninstall.exe"]) put(target, rel, `${rel} old`);
  for (const rel of data) put(target, rel, "mine");
}
const program_files = (app) => [`${app.main}.exe`, "app.dat", ...app.resources, ...app.binaries];
function complete(folder, app, version) {
  for (const rel of program_files(app)) assert.equal(text(folder, rel), `${rel} ${version}`, rel);
}
function kept(folder, app, data = app.data) {
  for (const rel of data) assert.equal(text(folder, rel), "mine", rel);
}

const APPS = [
  { app: "CodeRight", main: "coderight", resources: ["coderight-engine\\coderight.exe"], binaries: [], data: ["state\\state.json"] },
  { app: "HeardRight", main: "heardright_next_bin", resources: ["vad\\model.onnx"], binaries: ["heardright-engine.exe", "heardright-dump-helper.exe"], data: ["history.db"] },
  { app: "MailRight", main: "mailright", resources: ["legal\\NOTICE.txt"], binaries: ["mailright-engine.exe", "mailright-core.exe"], data: ["mailright.sqlite"] },
  { app: "ViewRight", main: "viewright", resources: ["legal\\NOTICE.txt"], binaries: ["viewright-cli.exe"], data: ["logs\\events.jsonl"] },
  { app: "ScrapeRight", main: "scraperight", resources: ["runtime\\yt-dlp.exe", "runtime\\_internal\\a.pyd"], binaries: ["scraperight-engine.exe"], data: ["jobs.json"] },
  { app: "RightPass", main: "rightpass", resources: [], binaries: ["rp.exe", "rp-mcp.exe"], data: ["vault.db"] },
];
const demo = { app: "Demo", main: "demo", resources: ["runtime\\model.bin"], binaries: ["helper.exe"], data: ["user.db", "logs\\events.jsonl"] };
const named = (suffix) => ({ ...demo, app: `Demo${suffix}` });

for (const row of APPS) {
  test(`${row.app}: an update over today's install swaps in the new program and keeps the data`, options, (t) => {
    const { root, target } = scene(t, row);
    today(target, row);
    assert.equal(install(build(root, row, { version: 2 }), target), 0);
    complete(target, row, 2);
    kept(target, row);
    for (const rel of program_files(row)) assert.equal(text(`${target}.nsis-previous`, rel), `${rel} old`);
    const laid = text(target, ".rk-files");
    assert.ok(laid.includes(`${row.main}.exe`), laid);
    for (const rel of row.data) assert.ok(!laid.includes(rel), laid);
    assert.ok(!fs.existsSync(`${target}.new`));
  });
}

/** Runs `body` while another process holds `file` open and shares it as `share` says. */
async function held(file, share, body) {
  const holder = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `$h = [IO.File]::Open('${file}', 'Open', 'Read', '${share}'); 'held'; Start-Sleep -Seconds 180`], { stdio: ["ignore", "pipe", "inherit"] });
  const gone = new Promise((resolve) => holder.once("exit", resolve));
  try {
    await new Promise((resolve, reject) => { holder.stdout.once("data", resolve); holder.once("exit", () => reject(new Error("the lock holder ended"))); });
    body();
  } finally { holder.kill(); await gone; }
}

test("1 a program file held open: the install refuses with 2, nothing changed, no .new left", options, async (t) => {
  const app = named("Held");
  const { root, target } = scene(t, app);
  today(target, app);
  const second = build(root, app, { version: 2 });
  await held(path.join(target, "helper.exe"), "Read", () => assert.equal(install(second, target), 2));
  complete(target, app, "old");
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.new`));
  assert.ok(!fs.existsSync(`${target}.nsis-previous`));
});

test("1 a program file held open in an app with open documents: silent exit 32, nothing changed", documents, async (t) => {
  const app = named("HeldDocs");
  const { root, target } = scene(t, app);
  today(target, app);
  const second = build(root, app, { version: 2, documentsApp: true });
  await held(path.join(target, "demo.exe"), "Read", () => assert.equal(install(second, target), 32));
  complete(target, app, "old");
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.new`));
});

test("2 the swap fails after the old folder was moved: the old version is back, complete, data included", options, (t) => {
  const app = named("Swap");
  const { root, target } = scene(t, app);
  today(target, app);
  assert.equal(install(build(root, app, { version: 2, fail: "swap" }), target), 2);
  complete(target, app, "old");
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.nsis-previous`), "the old folder was moved back, not copied");
  assert.equal(install(build(root, app, { version: 3 }), target), 0);
  complete(target, app, 3);
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.new`));
});

test("3a the installer killed after staging: the old version stays and the next run ends with one complete version", options, (t) => {
  const app = named("KillStaged");
  const { root, target } = scene(t, app);
  today(target, app);
  assert.equal(install(build(root, app, { version: 2, fail: "kill" }), target), 9);
  complete(target, app, "old");
  assert.ok(fs.existsSync(`${target}.new`), "the kill left the staged copy");
  assert.equal(install(build(root, app, { version: 3 }), target), 0);
  complete(target, app, 3);
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.new`));
});

test("3b the installer killed between the two moves: the next run ends with one complete version", options, (t) => {
  const app = named("KillMoves");
  const { root, target } = scene(t, app);
  today(target, app);
  assert.equal(install(build(root, app, { version: 2, fail: "kill" }), target), 9);
  // The first of the swap's two moves, as the killed installer would have left it.
  fs.renameSync(target, `${target}.nsis-previous`);
  assert.equal(install(build(root, app, { version: 3 }), target), 0);
  complete(target, app, 3);
  kept(target, app);
  complete(`${target}.nsis-previous`, app, "old");
  assert.ok(!fs.existsSync(`${target}.new`));
});

test("4 an incomplete staged payload is refused and nothing changes", options, (t) => {
  const app = named("Short");
  const { root, target } = scene(t, app);
  today(target, app);
  assert.equal(install(build(root, app, { version: 2, required: "runtime\\absent.dll" }), target), 2);
  complete(target, app, "old");
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.new`));
  assert.ok(!fs.existsSync(`${target}.nsis-previous`));
});

const starts = (root) => (fs.existsSync(path.join(root, "started")) ? fs.readFileSync(path.join(root, "started"), "utf8") : "");
async function started(root, expected) {
  for (let i = 0; i < 150 && starts(root) !== expected; i++) await sleep(100);
  return starts(root);
}
/** The old program, running from the install folder. */
async function running(root, target) {
  fs.writeFileSync(path.join(root, "stay"), "");
  put(target, "demo.exe", program(root, "old"));
  const app = spawn(path.join(target, "demo.exe"), { cwd: root, stdio: "ignore" });
  const gone = new Promise((resolve) => app.once("exit", resolve));
  assert.equal(await started(root, "old;"), "old;");
  return { app, gone };
}

test("5 an app stopped for an install that then fails is started again", options, async (t) => {
  const app = named("Restart");
  const { root, target } = scene(t, app);
  today(target, app);
  const second = build(root, app, { version: 2, fail: "swap" });
  const old = await running(root, target);
  assert.equal(install(second, target), 2);
  await old.gone;
  assert.equal(await started(root, "old;old;"), "old;old;");
});

test("5 a silent install never stops an app with open documents: exit 32, nothing changed", documents, async (t) => {
  const app = named("Documents");
  const { root, target } = scene(t, app);
  today(target, app);
  const second = build(root, app, { version: 2, documentsApp: true });
  const old = await running(root, target);
  try {
    assert.equal(install(second, target), 32);
    assert.doesNotThrow(() => process.kill(old.app.pid, 0), "the app still runs"); // asks Windows now; exitCode waits for the event loop
  } finally { fs.rmSync(path.join(root, "stay"), { force: true }); await old.gone; }
  assert.equal(text(target, "app.dat"), "app.dat old");
  assert.ok(!fs.existsSync(`${target}.new`));
});

test("6 an older installer over a newer install is refused", options, (t) => {
  const app = named("Older");
  const { root, key, target } = scene(t, app);
  assert.equal(install(build(root, app, { version: 3 }), target), 0);
  // Stands for the uninstall entry, which the template writes after the blocks built here.
  assert.equal(spawnSync("reg", ["add", key, "/v", "DisplayVersion", "/d", "3.0.0", "/f"]).status, 0);
  assert.equal(install(build(root, app, { version: 2 }), target), 2);
  complete(target, app, 3);
  assert.ok(!fs.existsSync(`${target}.new`));
});

test("7 after the folder is closed, the next updates and the uninstall work as the normal user", options, (t) => {
  const app = named("Closed");
  const { root, target } = scene(t, app);
  today(target, app);
  assert.equal(install(build(root, app, { version: 2 }), target), 0);
  assert.ok(closed(target), "the folder is closed to writes");
  for (const version of [3, 4]) {
    assert.equal(install(build(root, app, { version }), target), 0, `update to ${version}`);
    complete(target, app, version);
    kept(target, app);
  }
  assert.equal(uninstall(root, target), 0);
  for (const rel of program_files(app)) assert.ok(!fs.existsSync(at(target, rel)), rel);
  kept(target, app);
  assert.ok(!fs.existsSync(`${target}.nsis-previous`));
});

test("7 an app that keeps its folder writable can still move its files out and write them", options, (t) => {
  const app = named("Writable");
  const { root, target } = scene(t, app);
  today(target, app);
  for (const version of [2, 3]) assert.equal(install(build(root, app, { version, defines: ["RK_VERIFIED_INSTALL"] }), target), 0);
  assert.ok(!closed(target));
  const moved = path.join(root, "moved.db");
  fs.renameSync(path.join(target, "user.db"), moved);
  fs.appendFileSync(moved, " and more");
  assert.equal(fs.readFileSync(moved, "utf8"), "mine and more");
});

test("8 a junction inside the install folder: its target survives update, failed update and uninstall", options, (t) => {
  const app = named("Junction");
  const { root, target } = scene(t, app);
  const outside = path.join(root, "outside");
  put(outside, "model.bin", "theirs");
  const survives = () => assert.equal(text(outside, "model.bin"), "theirs");
  today(target, app);
  fs.symlinkSync(outside, path.join(target, "models"), "junction");
  assert.equal(install(build(root, app, { version: 2 }), target), 0);
  survives();
  assert.ok(fs.lstatSync(path.join(target, "models")).isSymbolicLink(), "the new folder holds the link, not a copy");
  assert.equal(install(build(root, app, { version: 3, fail: "swap" }), target), 2);
  survives();
  complete(target, app, 2);
  // This one removes the earlier previous folders, each holding the link.
  for (const version of [4, 5]) assert.equal(install(build(root, app, { version }), target), 0);
  survives();
  assert.equal(uninstall(root, target), 0);
  survives();
});

const regSet = (key, name, value) => assert.equal(spawnSync("reg", ["add", key, "/v", name, "/d", value, "/f"]).status, 0);
const beside = (root, prefix) => fs.readdirSync(root).filter((name) => name.startsWith(prefix));

test("an update that renames the program still refuses an older build and keeps one rollback copy", options, (t) => {
  const app = named("Renamed");
  const renamed = { ...app, main: "demo2" };
  const { root, key } = scene(t, app);
  // Named after the product, so a folder without the new program name is not refused as someone else's.
  const target = path.join(root, `RkTest${app.app}`);
  const installed = (name, version) => { regSet(key, "MainBinaryName", `${name}.exe`); regSet(key, "DisplayVersion", `${version}.0.0`); };
  assert.equal(install(build(root, app, { version: 3 }), target), 0);
  // Stands for the uninstall entry, which the template writes after the blocks built here.
  installed("demo", 3);
  assert.equal(install(build(root, renamed, { version: 2 }), target), 2);
  complete(target, app, 3);
  assert.equal(install(build(root, renamed, { version: 4 }), target), 0);
  complete(target, renamed, 4);
  installed("demo2", 4);
  // Rotates the copy that still holds the old program name.
  assert.equal(install(build(root, renamed, { version: 5 }), target), 0);
  complete(target, renamed, 5);
  assert.deepEqual(beside(root, `RkTest${app.app}.`), [`RkTest${app.app}.nsis-previous`]);
});

test("a failed swap over a folder of kept files puts that folder back", options, (t) => {
  const app = named("KeptBack");
  const { root } = scene(t, app);
  const target = path.join(root, `RkTest${app.app}`);
  for (const rel of app.data) put(target, rel, "mine");
  assert.equal(install(build(root, app, { version: 2, fail: "swap" }), target), 2);
  kept(target, app);
  assert.deepEqual(beside(root, `RkTest${app.app}.kept-`), []);
});

test("the app is started through one macro that drops the installer's elevation", documents, (t) => {
  for (const file of [appHooks, documentHooks]) {
    const source = fs.readFileSync(file, "utf8").replace(/!macro RK_RUN_AS_PERSON[\s\S]*?!macroend/, "");
    assert.doesNotMatch(source, /^\s*Exec '"\$INSTDIR\\\$\{(EXE|RK_MAIN_EXE)\}/m, file);
  }
  const app = named("PerMachine");
  const { root } = scene(t, app);
  // Compiled, not run: a per-machine installer needs an administrator.
  build(root, app, { version: 2, documentsApp: true, installMode: "perMachine" });
});

test("legacy cleanup removes adjacent uninstall entries and never follows a junction", options, (t) => {
  const { root } = scene(t, named("Legacy"));
  const uninstallRoot = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
  const keys = ["a", "b"].map((suffix) => `${uninstallRoot}\\RkTestLegacy-${process.pid}-${suffix}`);
  t.after(() => keys.forEach((key) => spawnSync("reg", ["delete", key, "/f"])));
  const label = `RkTest legacy ${process.pid}`;
  for (const key of keys) regSet(key, "DisplayName", label);
  put(path.join(root, "outside"), "theirs.txt", "theirs");
  put(path.join(root, "legacy"), "old.exe", "old");
  fs.symlinkSync(path.join(root, "outside"), path.join(root, "legacy", "link"), "junction");
  const exe = path.join(root, "cleanup.exe");
  compile(`${exe}.nsi`, ["Unicode true", "RequestExecutionLevel user", "SilentInstall silent", "!include LogicLib.nsh", `!include "${appHooks}"`, `OutFile "${exe}"`, "Section",
    `!insertmacro RK_REMOVE_LEGACY_UNINSTALL_ENTRY "${label}"`, `!insertmacro RK_REMOVE_LEGACY_INSTALL_DIR "${root}" "legacy"`, "SectionEnd", ""].join("\n"));
  assert.equal(run(exe, ["/S"]), 0);
  for (const key of keys) assert.notEqual(spawnSync("reg", ["query", key]).status, 0, key);
  assert.ok(!fs.existsSync(path.join(root, "legacy")));
  assert.equal(text(path.join(root, "outside"), "theirs.txt"), "theirs");
});

test("a folder whose link cannot be removed is kept, and the log says so", options, (t) => {
  const { root } = scene(t, named("Stuck"));
  const stuck = path.join(root, "legacy");
  const link = path.join(stuck, "link");
  put(path.join(root, "outside"), "theirs.txt", "theirs");
  put(stuck, "old.exe", "old");
  fs.symlinkSync(path.join(root, "outside"), link, "junction");
  const acl = (...args) => assert.equal(spawnSync("icacls", args).status, 0, args.join(" "));
  // Neither the link nor its folder lets it go. Taken back here, for the temp folder could not be removed with it on.
  acl(link, "/deny", "*S-1-1-0:(D)", "/L");
  acl(stuck, "/deny", "*S-1-1-0:(DC)");
  try {
    const exe = path.join(root, "cleanup.exe");
    const log = path.join(root, "said.txt");
    compile(`${exe}.nsi`, ["Unicode true", "RequestExecutionLevel user", "SilentInstall silent", "!include LogicLib.nsh", `!include "${appHooks}"`, `OutFile "${exe}"`,
      "!macro RkLog TEXT", `FileOpen $9 "${log}" a`, 'FileWrite $9 "${TEXT}"', "FileClose $9", "!macroend",
      "Section", `!insertmacro RK_REMOVE_LEGACY_INSTALL_DIR "${root}" "legacy"`, "SectionEnd", ""].join("\n"));
    assert.equal(run(exe, ["/S"]), 0);
    assert.equal(text(stuck, "old.exe"), "old");
    assert.equal(text(path.join(root, "outside"), "theirs.txt"), "theirs");
    assert.match(fs.readFileSync(log, "utf8"), /could not be removed/);
  } finally {
    acl(stuck, "/remove:d", "*S-1-1-0");
    acl(link, "/remove:d", "*S-1-1-0", "/L");
  }
});

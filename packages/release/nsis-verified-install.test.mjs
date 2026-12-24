// The RK_VERIFIED_INSTALL path of templates/nsis-in-place-upgrade.nsi and RK_REMOVE_DIR_NO_FOLLOW, run for real: an
// installer is built from the template's own marked blocks with makensis and installed silently into a temp folder.
// The other switches change sections an installer cannot be built from without Tauri, so the last tests read the script
// those switches leave. Windows only; RK_MAKENSIS names makensis.exe when Tauri's copy is absent.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const template = fs.readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const appHooks = fileURLToPath(new URL("./templates/nsis-app-hooks.nsh", import.meta.url));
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

const REQUIRED = "engine\\engine.exe";

/** An installer of demo.exe and engine\engine.exe. `required` is the program file the app says must be there. */
function build(root, version, required = REQUIRED) {
  const dir = path.join(root, `v${version}`);
  const source = (rel) => path.join(dir, "payload", ...rel.split("\\"));
  for (const rel of ["demo.exe", REQUIRED]) {
    fs.mkdirSync(path.dirname(source(rel)), { recursive: true });
    fs.writeFileSync(source(rel), `${rel} ${version}`);
  }
  const values = { dirs: ["engine"], resources: [[source(REQUIRED), REQUIRED]], binaries: [] };
  const installer = path.join(dir, "setup.exe");
  const script = [
    "Unicode true", "RequestExecutionLevel user", "!include LogicLib.nsh", "!include FileFunc.nsh",
    `OutFile "${installer}"`, "Name \"Demo\"",
    "!define MAINBINARYNAME \"demo\"", `!define MAINBINARYSRCPATH "${source("demo.exe")}"`, `!define VERSION "${version}"`,
    `!include "${appHooks}"`,
    "!define RK_VERIFIED_INSTALL", "!define RK_INSTALL_LOG", `!define RK_REQUIRED_FILE "${required}"`,
    "!define RK_TEXT_STILL_RUNNING \"still running\"", "!define RK_TEXT_NO_ROLLBACK \"no rollback\"",
    "!macro RK_ABORT_INSTALL_FAILED STEP CODE LOG", "Abort \"failed at ${STEP}\"", "!macroend",
    "!macro RK_APP_BEFORE_COPY", "!insertmacro RK_REMOVE_DIR_NO_FOLLOW \"$INSTDIR.previous\" \"previous stays\"", "!macroend",
    "Var RkInstallStep", "Var RkHadInstall",
    block("rk-log"),
    block("rk-require-closed"),
    render(block("rk-verified-functions"), values),
    "Section", "SetOutPath $INSTDIR", render(block("rk-plain-install"), values), "SectionEnd", "",
  ].join("\n");
  const nsi = path.join(dir, "setup.nsi");
  fs.writeFileSync(nsi, `\uFEFF${script}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
  return installer;
}

const install = (installer, target) => spawnSync(installer, ["/S", `/D=${target}`], { windowsVerbatimArguments: true, timeout: 120000 }).status;
const read = (target, rel) => fs.readFileSync(path.join(target, ...rel.split("\\")), "utf8");
const log = (target, version) => read(target, `logs\\install-${version}.log`);

function scene(body) {
  return async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-verified-"));
    try {
      await body({ root, target: path.join(root, "installed") });
    } finally { fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 }); }
  };
}

test("an install replaces the files in place and logs its steps", { skip }, scene(({ root, target }) => {
  assert.equal(install(build(root, 1), target), 0);
  assert.equal(install(build(root, 2), target), 0);
  assert.equal(read(target, "demo.exe"), "demo.exe 2");
  assert.equal(read(target, REQUIRED), `${REQUIRED} 2`);
  assert.match(log(target, 2), /extract-in-place ok[\s\S]*verify-install ok/);
  assert.equal(fs.existsSync(path.join(target, ".rk-install-backup")), false);
}));

test("a held program file refuses the install with nothing changed", { skip }, scene(async ({ root, target }) => {
  assert.equal(install(build(root, 1), target), 0);
  const second = build(root, 2);
  const holder = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `$h = [IO.File]::Open('${path.join(target, "engine", "engine.exe")}', 'Open', 'Read', 'Read'); 'held'; Start-Sleep -Seconds 90`], { stdio: ["ignore", "pipe", "inherit"] });
  try {
    await new Promise((resolve, reject) => { holder.stdout.once("data", resolve); holder.once("exit", () => reject(new Error("the lock holder ended"))); });
    assert.equal(install(second, target), 2);
  } finally { const gone = new Promise((resolve) => holder.once("exit", resolve)); holder.kill(); await gone; }
  assert.equal(read(target, "demo.exe"), "demo.exe 1");
  assert.match(log(target, 2), /refused: /);
}));

test("a failed first install removes what it wrote, a failed later one keeps it and says how to go back", { skip }, scene(({ root, target }) => {
  assert.equal(install(build(root, 1, "absent.exe"), target), 2);
  assert.equal(fs.existsSync(path.join(target, "demo.exe")), false);
  assert.equal(fs.existsSync(path.join(target, "engine", "engine.exe")), false);
  assert.equal(install(build(root, 2), target), 0);
  assert.equal(install(build(root, 3, "absent.exe"), target), 2);
  assert.equal(read(target, "demo.exe"), "demo.exe 3");
  assert.match(log(target, 3), /verify-install exit=[\s\S]*no rollback/);
}));

test("a junction in the old rollback folder is unlinked, never followed", { skip }, scene(({ root, target }) => {
  const kept = path.join(root, "kept");
  fs.mkdirSync(kept);
  fs.writeFileSync(path.join(kept, "precious.txt"), "precious");
  fs.symlinkSync(kept, `${target}.previous`, "junction");
  assert.equal(install(build(root, 1), target), 0);
  assert.equal(fs.existsSync(`${target}.previous`), false);
  assert.equal(fs.readFileSync(path.join(kept, "precious.txt"), "utf8"), "precious");
  fs.mkdirSync(`${target}.previous`);
  fs.writeFileSync(path.join(`${target}.previous`, "old.txt"), "old");
  assert.equal(install(build(root, 2), target), 0);
  assert.equal(fs.existsSync(`${target}.previous`), false);
}));

/** The template as the preprocessor leaves it for `defines`; only !ifdef and !ifndef are decided, other blocks stay. */
function preprocessed(defines) {
  const stack = [];
  const out = [];
  for (const line of template.split("\n")) {
    const [word, name] = line.trim().split(/\s+/);
    if (word === "!ifdef" || word === "!ifndef") stack.push({ keep: defines.includes(name) === (word === "!ifdef") });
    else if (word === "!if" || word === "!ifmacrodef" || word === "!ifmacrondef") stack.push({ keep: true, other: true });
    else if (word === "!else") { const top = stack.at(-1); if (!top.other) top.keep = !top.keep; }
    else if (word === "!endif") stack.pop();
    else if (stack.every((frame) => frame.keep) && !line.trim().startsWith(";")) out.push(line);
  }
  assert.equal(stack.length, 0, "unbalanced preprocessor blocks");
  return out.join("\n");
}

const GUARDED = {
  RK_NEVER_STOP_APP: /!insertmacro CheckIfAppIsRunning/,
  RK_KEEP_APP_DATA: /RmDir \/r "\$APPDATA\\\$\{BUNDLEID\}"|un\.ConfirmShow/,
  RK_NO_REINSTALL_PAGE: /Page custom PageReinstall/,
  RK_KEEP_URL_SCHEMES: /DeleteRegKey SHCTX "Software\\Classes/,
  RK_NO_AUTO_CLOSE: /SetAutoClose true/,
};

test("each switch removes its step, and an app without it keeps the step", () => {
  const stock = preprocessed([]);
  for (const [name, step] of Object.entries(GUARDED)) {
    assert.match(stock, step, name);
    assert.doesNotMatch(preprocessed([name]), step, name);
  }
});

test("a fixed install root is set only for an app that asks", () => {
  const root = /StrCpy \$INSTDIR "\$LOCALAPPDATA\\\$\{PRODUCTNAME\}"/g;
  const count = (text) => (text.match(root) ?? []).length;
  assert.equal(count(preprocessed(["RK_FIXED_INSTALL_ROOT"])), count(preprocessed([])) + 1);
});

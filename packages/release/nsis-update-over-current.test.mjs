// An update over what today's installer left (plain files, no .rk-files), run for real for each app's file set: an
// installer is built from the template's rk-install-files block. Windows only; RK_MAKENSIS names makensis.exe.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const template = fs.readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const appHooks = fileURLToPath(new URL("./templates/nsis-app-hooks.nsh", import.meta.url));
const makensis = [process.env.RK_MAKENSIS, process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, "tauri", "NSIS", "makensis.exe"), "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe"].find((file) => file && fs.existsSync(file));
const skip = (process.platform !== "win32" && "not run: an NSIS installer runs only on Windows") || (!makensis && "not run: no makensis.exe (set RK_MAKENSIS)");
const block = (name) => {
  const found = new RegExp(`; >>> ${name}[^\\n]*\\n([\\s\\S]*?); <<< ${name}`).exec(template);
  assert.ok(found, `the template has no ${name} block`);
  return found[1];
};
// The only handlebars constructs the block uses.
function render(text, { dirs, resources, binaries }) {
  const each = (source, name, items, fill) => source.replace(new RegExp(`\\{\\{#each ${name}\\}\\}([\\s\\S]*?)\\{\\{/each\\}\\}`, "g"), (_all, body) => items.map((item) => fill(body.replaceAll("\\\\{{", "\\{{"), item)).join(""));
  let out = each(text, "resources_dirs", dirs, (body, dir) => body.replaceAll("{{this}}", dir));
  out = each(out, "resources", resources, (body, [source, dest]) => body.replaceAll("{{this.[1]}}", dest).replaceAll("{{no-escape @key}}", source));
  return each(out, "binaries", binaries, (body, [source, dest]) => body.replaceAll("{{this}}", dest).replaceAll("{{no-escape @key}}", source));
}

const APPS = [
  { app: "CodeRight", main: "coderight", resources: ["coderight-engine\\coderight-engine.exe"], binaries: [], data: ["state.json"] },
  { app: "HeardRight", main: "heardright_next_bin", resources: [], binaries: ["heardright-engine.exe", "heardright-dump-helper.exe"], data: ["history.db"] },
  { app: "MailRight", main: "mailright", resources: [], binaries: [], data: ["mailright.sqlite"] },
  { app: "ViewRight", main: "viewright", resources: [], binaries: [], data: ["logs\\events.jsonl"] },
  { app: "ScrapeRight", main: "scraperight", resources: ["runtime\\node.exe", "runtime\\worker.js"], binaries: [], data: ["jobs.json"] },
  { app: "RightPass", main: "rightpass", resources: [], binaries: ["rp.exe", "rp-mcp.exe"], data: ["vault.db"] },
];

const at = (folder, rel) => path.join(folder, ...rel.split("\\"));
function put(folder, rel, text) {
  fs.mkdirSync(path.dirname(at(folder, rel)), { recursive: true });
  fs.writeFileSync(at(folder, rel), text);
}

function build(root, { app, main, resources, binaries }) {
  const payload = path.join(root, "payload");
  for (const rel of [`${main}.exe`, ...resources, ...binaries]) put(payload, rel, `${rel} new`);
  const pairs = (list) => list.map((rel) => [at(payload, rel), rel]);
  const dirs = [...new Set(resources.filter((rel) => rel.includes("\\")).map((rel) => rel.slice(0, rel.lastIndexOf("\\"))))];
  const installer = path.join(root, "setup.exe");
  const script = [
    "Unicode true", "RequestExecutionLevel user", "!include LogicLib.nsh", "!include FileFunc.nsh",
    `OutFile "${installer}"`, `Name "${app}"`,
    `!define PRODUCTNAME "RkTest${app}"`, "!define MANUFACTURER \"RightKitTest\"", `!define MAINBINARYNAME "${main}"`,
    `!define MAINBINARYSRCPATH "${at(payload, `${main}.exe`)}"`, "!define VERSION \"2.0.0\"",
    "!define INSTALLMODE \"currentUser\"", `!define BUNDLEID "test.rightkit.${app}"`,
    "!define UNINSTKEY \"Software\\RightKitTest\\${PRODUCTNAME}\"",
    "!define MANUKEY \"Software\\${MANUFACTURER}\"", "!define MANUPRODUCTKEY \"${MANUKEY}\\${PRODUCTNAME}\"",
    `!include "${appHooks}"`,
    "Var PassiveMode", "Var UpdateMode",
    "!insertmacro RK_DEFINE_RESTART_STOPPED \"${MAINBINARYNAME}.exe\"",
    block("rk-log"),
    "Function RkRefuse", "Pop $0", "DetailPrint $0", "SetErrorLevel 2", "Abort", "FunctionEnd",
    "Section", "SetOutPath $INSTDIR", render(block("rk-install-files"), { dirs, resources: pairs(resources), binaries: pairs(binaries) }), "SectionEnd", "",
  ].join("\n");
  const nsi = path.join(root, "setup.nsi");
  fs.writeFileSync(nsi, `\uFEFF${script}`);
  const made = spawnSync(makensis, ["/V2", nsi], { encoding: "utf8" });
  assert.equal(made.status, 0, `${made.stdout}\n${made.stderr}`);
  return installer;
}

for (const row of APPS) {
  test(`${row.app}: an update over today's install swaps in the new program and keeps the data`, { skip }, () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-nsis-update-"));
    const target = path.join(root, "installed");
    const program = [`${row.main}.exe`, ...row.resources, ...row.binaries];
    try {
      const installer = build(root, row);
      for (const rel of [...program, "uninstall.exe"]) put(target, rel, `${rel} old`);
      for (const rel of row.data) put(target, rel, "mine");
      assert.equal(spawnSync(installer, ["/S", `/D=${target}`], { windowsVerbatimArguments: true, timeout: 120000 }).status, 0);
      for (const rel of program) {
        assert.equal(fs.readFileSync(at(target, rel), "utf8"), `${rel} new`);
        assert.equal(fs.readFileSync(at(`${target}.nsis-previous`, rel), "utf8"), `${rel} old`);
      }
      for (const rel of row.data) assert.equal(fs.readFileSync(at(target, rel), "utf8"), "mine");
      const laid = fs.readFileSync(path.join(target, ".rk-files"), "utf8");
      assert.ok(laid.includes(`${row.main}.exe`), laid);
      for (const rel of row.data) assert.ok(!laid.includes(rel), laid);
      assert.ok(!fs.existsSync(`${target}.new`));
    } finally {
      fs.rmSync(root, { recursive: true, force: true, maxRetries: 30, retryDelay: 100 });
    }
  });
}

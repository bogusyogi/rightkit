import { test } from "node:test";
import assert from "node:assert/strict";
import { explainWindowsPnpm, windowsPnpmIdentity } from "./snapshot-dependency-reuse.mjs";

const files = (map) => ({ exists: (f) => Object.hasOwn(map, f), readFile: (f) => { if (!Object.hasOwn(map, f)) throw new Error(`ENOENT ${f}`); return Buffer.from(map[f], "latin1"); }, execPath: "C:\\node\\node.exe" });

test("NN12: Windows pnpm is named by the shim and the program it starts", () => {
  const bin = "C:\\Users\\u\\AppData\\Local\\pnpm\\bin";
  const env = { Path: `relative;${bin};C:\\other`, PATHEXT: ".COM;.EXE;.BAT;.CMD" };
  const shim = '@SETLOCAL\r\n@"%~dp0\\..\\global\\v11\\x\\node_modules\\pnpm\\pnpm"   %*\r\n';
  const exe = "C:\\Users\\u\\AppData\\Local\\pnpm\\global\\v11\\x\\node_modules\\pnpm\\pnpm.exe";
  const got = windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: shim, [exe]: "MZ native", [exe.replace(/\.exe$/, "")]: "# placeholder" }));
  assert.deepEqual(got.map(([f]) => f), [`${bin}\\pnpm.cmd`, exe]);
  const other = windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: shim, [exe]: "MZ other" }));
  assert.notEqual(other[1][1], got[1][1]);
  const js = windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: '@"%~dp0\\node_modules\\pnpm\\bin\\pnpm.cjs" %*\r\n', [`${bin}\\node_modules\\pnpm\\bin\\pnpm.cjs`]: "js", "C:\\node\\node.exe": "MZ node" }));
  assert.deepEqual(js.map(([f]) => f), [`${bin}\\pnpm.cmd`, `${bin}\\node_modules\\pnpm\\bin\\pnpm.cjs`, "C:\\node\\node.exe"]);
  assert.deepEqual(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.exe`]: "MZ" })).map(([f]) => f), [`${bin}\\pnpm.exe`]);
  assert.equal(windowsPnpmIdentity(env, files({})), null);
  assert.equal(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: '@"%NODE%" "%~dp0\\pnpm.cjs" %*' })), null);
  assert.equal(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: '@"%~dp0\\a" %*\r\n@"%~dp0\\b" %*' })), null);
  assert.equal(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: shim, [exe]: "#!/bin/sh" })), null);
  assert.equal(windowsPnpmIdentity({ Path: "relative" }, files({ "relative\\pnpm.cmd": shim })), null);
});

test("rightkit#2361: pnpm 12.29.0 restores the title before handing off to the native program", () => {
  const env = { Path: "C:\\pnpm\\bin" };
  const cmd = "C:\\pnpm\\bin\\pnpm.cmd";
  const exe = "C:\\pnpm\\global\\v11\\x\\node_modules\\pnpm\\pnpm.exe";
  const restore = '@GOTO #_undefined_# 2>NUL || (IF "%_PNPM_RESTORE_TITLE%"=="1" TITLE %COMSPEC%) & ';
  const target = '"%~dp0\\..\\global\\v11\\x\\node_modules\\pnpm\\pnpm.exe"  %*';
  const run = restore + target;
  const inspect = (line, bytes = "MZ pnpm", pathsOnly = false) => explainWindowsPnpm(env, {
    ...files({ [cmd]: "@SETLOCAL\r\n" + line + "\r\n", [exe]: bytes }), pathsOnly,
  });
  const bound = inspect(run).components;
  assert.deepEqual(bound?.map(([file]) => file), [cmd, exe]);
  assert.notEqual(inspect(target).components[0][1], bound[0][1], "shim bytes affect identity");
  assert.notEqual(inspect(run, "MZ changed").components[1][1], bound[1][1], "program bytes affect identity");
  assert.deepEqual(inspect(run, "MZ", true).components, [[cmd, ""], [exe, ""]]);
  assert.equal(inspect(run, "#!").components, null);
  assert.equal(windowsPnpmIdentity(env, files({ [cmd]: run })), null);
  for (const line of [
    "echo other & " + target, "echo other & " + run, restore + "echo other & " + target,
    run.replace("TITLE %COMSPEC%", "TITLE %OTHER%"), run.replace("%~dp0", "%dp0%"),
    run.replace("global", "%GLOBAL%"), run.replace("global", "!GLOBAL!"),
    restore + '"' + exe + '"  %*', run.replace("..\\global", "C:\\pnpm\\global"),
    run.replace("..\\global", "\\global"), restore + 'node "%~dp0bin\\pnpm.mjs" %*',
    run.replace("pnpm.exe", "foo.js"), run.replace("pnpm.exe", "other.exe"),
    run + " & echo tail", run + " --extra",
  ]) assert.match(inspect(line).why ?? "", /names no program/, line);
  assert.equal(inspect(run + "\r\n" + target).components, null);
});

test("pathsOnly names the same program from a two-byte prefix read (pnpmConfigDependencies reads nothing big)", () => {
  const bin = "C:\\Users\\u\\AppData\\Local\\pnpm\\bin";
  const env = { Path: bin, PATHEXT: ".COM;.EXE;.BAT;.CMD" };
  const shim = '@SETLOCAL\r\n@"%~dp0\\..\\global\\v11\\x\\node_modules\\pnpm\\pnpm"   %*\r\n';
  const exe = "C:\\Users\\u\\AppData\\Local\\pnpm\\global\\v11\\x\\node_modules\\pnpm\\pnpm.exe";
  const map = { [`${bin}\\pnpm.cmd`]: shim, [exe]: "MZ native" };
  const prefix = { exists: (f) => Object.hasOwn(map, f), readFile: (f) => Buffer.from(map[f], "latin1").subarray(0, f === exe ? 2 : undefined), execPath: "C:\\node\\node.exe", pathsOnly: true };
  assert.deepEqual(windowsPnpmIdentity(env, prefix).map(([f]) => f), [`${bin}\\pnpm.cmd`, exe]);
  const empty = { ...prefix, readFile: (f) => (f === exe ? Buffer.alloc(0) : Buffer.from(map[f], "latin1")) };
  assert.equal(windowsPnpmIdentity(env, empty), null);
});

test("NN12: with no HOME and pnpm's userconfig undefined, Windows takes ~/.npmrc from USERPROFILE (the Dell gate's environment)", async () => {
  const { pnpmConfigIdentity } = await import("./snapshot-dependency-reuse.mjs");
  const answers = { "list --json": "{}", "get userconfig": "undefined", "get globalconfig": process.platform === "win32" ? "C:\\nowhere\\pnpm\\config.yaml" : "/nowhere/pnpm/config.yaml" };
  const spawn = (_cmd, args) => ({ status: 0, stdout: answers[args.slice(1).join(" ")] ?? "" });
  const env = process.platform === "win32" ? { USERPROFILE: "C:\\nowhere\\home" } : { HOME: "/nowhere/home" };
  assert.equal(typeof pnpmConfigIdentity({ dir: ".", env, spawn }), "string");
  assert.throws(() => pnpmConfigIdentity({ dir: ".", env: {}, spawn }), /config-path-unknown/);
});

test("bogusyogi/rightkit#1873: npm's %dp0% shim, an absolute target and a target with its .exe are bound to the program they start", () => {
  const bin = "C:\\Users\\runneradmin\\setup-pnpm\\node_modules\\.bin";
  const env = { Path: bin, PATHEXT: ".COM;.EXE;.BAT;.CMD" };
  const exe = "C:\\Users\\runneradmin\\setup-pnpm\\node_modules\\pnpm\\pnpm.exe";
  const npmShim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\..\\pnpm\\pnpm.exe\"   %*\r\n";
  assert.deepEqual(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: npmShim, [exe]: "MZ native" })).map(([f]) => f), [`${bin}\\pnpm.cmd`, exe]);
  const noExt = npmShim.replace("pnpm.exe", "pnpm");
  assert.deepEqual(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: noExt, [exe]: "MZ native" })).map(([f]) => f), [`${bin}\\pnpm.cmd`, exe]);
  const absolute = `@SETLOCAL\r\n@"${exe}"   %*\r\n`;
  assert.deepEqual(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: absolute, [exe]: "MZ native" })).map(([f]) => f), [`${bin}\\pnpm.cmd`, exe]);
  assert.equal(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: npmShim, [exe]: "#!/bin/sh" })), null);
  assert.equal(windowsPnpmIdentity(env, files({ [`${bin}\\pnpm.cmd`]: npmShim.replace("pnpm.exe", "pnpm.ps1") })), null);
  const why = explainWindowsPnpm(env, files({ [`${bin}\\pnpm.cmd`]: npmShim }));
  assert.equal(why.components, null);
  assert.equal(why.found, `${bin}\\pnpm.cmd`);
  assert.match(why.why, /pnpm\.exe does not exist/);
  assert.match(why.run, /%dp0%/);
  assert.match(explainWindowsPnpm({ Path: bin }, files({})).why, /no pnpm/);
  assert.match(explainWindowsPnpm(env, files({ [`${bin}\\pnpm.cmd`]: '@"%~dp0\\a" %*\r\n@"%~dp0\\b" %*' })).why, /2 lines/);
});

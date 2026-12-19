import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { resolveLaunch, runRecipeBuild } from "./recipe-build.mjs";

const refused = (fn) => assert.throws(fn, (error) => error.code === "RECIPE_BUILD_LAUNCH_UNSAFE");

test("npm_execpath must be absolute for the platform, or the launch is refused", () => {
  refused(() => resolveLaunch({ cmd: "pnpm", args: ["build"], env: { npm_execpath: "pnpm.exe" }, execPath: "node.exe", platform: "win32" }));
  refused(() => resolveLaunch({ cmd: "pnpm", args: ["build"], env: { npm_execpath: "pnpm.cjs" }, execPath: "/node", platform: "darwin" }));
  assert.deepEqual(
    resolveLaunch({ cmd: "pnpm", args: ["build"], env: { npm_execpath: "C:\\pnpm\\pnpm.exe" }, execPath: "node.exe", platform: "win32" }),
    { command: "C:\\pnpm\\pnpm.exe", args: ["build"], shell: false },
  );
  assert.deepEqual(
    resolveLaunch({ cmd: "pnpm", args: ["build"], env: { npm_execpath: "/opt/pnpm/pnpm.cjs" }, execPath: "/node", platform: "darwin" }),
    { command: "/node", args: ["/opt/pnpm/pnpm.cjs", "build"], shell: false },
  );
});

test("a Windows shell launch refuses arguments with whitespace, ; , or =", () => {
  for (const args of [["--config", "C:\\Program Files\\app"], ["--features", "a;b"], ["--features", "a,b"], ["--target=x86_64-pc-windows-msvc"], ["a\tb"]]) {
    refused(() => resolveLaunch({ cmd: "pnpm", args, platform: "win32", env: {} }));
  }
  refused(() => resolveLaunch({ cmd: "tool cmd", args: ["build"], platform: "win32", env: {} }));
});

test("a Windows shell launch still accepts plain arguments", () => {
  assert.deepEqual(
    resolveLaunch({ cmd: "pnpm", args: ["exec", "tauri", "build", "--target", "x86_64-pc-windows-msvc", "--no-bundle"], platform: "win32", env: {} }),
    { command: "pnpm", args: ["exec", "tauri", "build", "--target", "x86_64-pc-windows-msvc", "--no-bundle"], shell: true },
  );
});

function runBuild({ cmd, args, platform }) {
  const calls = [];
  const spawnSync = (command, argv, options) => { calls.push({ command, argv, options }); return { status: 0 }; };
  runRecipeBuild({ version: 1, steps: [{ phase: "build", cmd, args }] }, {
    appRoot: path.resolve("recipe-build-test-app"),
    env: {},
    platform,
    spawnSync,
    door: () => null,
    log: () => {},
  });
  assert.equal(calls.length, 1);
  return calls[0].options;
}

test("a Windows shell step sets NoDefaultCurrentDirectoryInExePath on the spawn env", () => {
  const options = runBuild({ cmd: "pnpm", args: ["build"], platform: "win32" });
  assert.equal(options.shell, true);
  assert.equal(options.env.NoDefaultCurrentDirectoryInExePath, "1");
});

test("a non-shell step does not set NoDefaultCurrentDirectoryInExePath", () => {
  const options = runBuild({ cmd: "tool.exe", args: ["build"], platform: "win32" });
  assert.equal(options.shell, false);
  assert.equal(Object.hasOwn(options.env, "NoDefaultCurrentDirectoryInExePath"), false);
});

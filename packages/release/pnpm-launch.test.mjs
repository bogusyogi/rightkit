import assert from "node:assert/strict";
import test from "node:test";
import { pnpmLaunch, resolveLaunch } from "./recipe-build.mjs";

test("a JavaScript npm_execpath runs under node", () => {
  for (const entry of ["/x/pnpm/bin/pnpm.cjs", "/x/pnpm.mjs", "/x/pnpm.js"]) {
    assert.deepEqual(pnpmLaunch(entry, ["exec", "tauri"], "/node"), { command: "/node", args: [entry, "exec", "tauri"] });
  }
});

test("a native npm_execpath (pnpm 12 standalone) runs as itself, never through node", () => {
  const native = "/Volumes/D/tools/pnpm-12.29.0-darwin-arm64/pnpm";
  assert.deepEqual(pnpmLaunch(native, ["exec", "tauri", "build"], "/node"), { command: native, args: ["exec", "tauri", "build"] });
  assert.deepEqual(resolveLaunch({ cmd: "pnpm", args: ["exec", "tauri"], env: { npm_execpath: native }, execPath: "/node", platform: "darwin" }), { command: native, args: ["exec", "tauri"], shell: false });
  assert.deepEqual(resolveLaunch({ cmd: "pnpm", args: ["build"], env: { npm_execpath: "C:\\pnpm\\pnpm.exe" }, execPath: "node.exe", platform: "win32" }), { command: "C:\\pnpm\\pnpm.exe", args: ["build"], shell: false });
});

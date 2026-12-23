import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { realHostPaths, resolveManagedRoots } from "./managed-roots.mjs";
import { locateManagedGate } from "./gate/go-door.mjs";
import { hostRunnerApprovalsPath } from "./release-qa-policy.mjs";
import { darwinKeyFile } from "./protected-credentials.mjs";

const WIN_REDIRECT = {
  USERPROFILE: "C:\\Users\\adrds\\ClaudeProfiles\\claude-b\\home",
  LOCALAPPDATA: "C:\\Users\\adrds\\ClaudeProfiles\\claude-b\\home\\AppData\\Local",
  APPDATA: "C:\\Users\\adrds\\ClaudeProfiles\\claude-b\\home\\AppData\\Roaming",
  SystemDrive: "C:",
};
const winOpts = { platform: "win32", userInfoFn: () => ({ username: "adrds", homedir: "x" }), exists: (dir) => dir === "C:\\Users\\adrds" };

test("on Windows a ClaudeProfiles redirection resolves to the real account's profile", () => {
  const real = realHostPaths({ env: WIN_REDIRECT, home: WIN_REDIRECT.USERPROFILE, tmp: "C:\\Users\\adrds\\ClaudeProfiles\\claude-b\\home\\AppData\\Local\\Temp", ...winOpts });
  assert.equal(real.redirected, true);
  assert.equal(real.home, "C:\\Users\\adrds");
  assert.equal(real.localAppData, "C:\\Users\\adrds\\AppData\\Local");
  assert.equal(real.appData, "C:\\Users\\adrds\\AppData\\Roaming");
  assert.equal(real.tmpdir, "C:\\Users\\adrds\\AppData\\Local\\Temp");
});

test("on macOS a ClaudeProfiles HOME resolves to the account's passwd home", () => {
  const real = realHostPaths({ env: { HOME: "/Users/a/ClaudeProfiles/p/home" }, platform: "darwin", tmp: "/tmp", userInfoFn: () => ({ username: "a", homedir: "/Users/a" }) });
  assert.equal(real.redirected, true);
  assert.equal(real.home, "/Users/a");
});

test("a redirection that cannot be unwrapped is left as given", () => {
  const real = realHostPaths({ env: WIN_REDIRECT, home: WIN_REDIRECT.USERPROFILE, ...winOpts, exists: () => false });
  assert.equal(real.redirected, false);
  assert.equal(real.home, WIN_REDIRECT.USERPROFILE);
});

test("an ordinary custom HOME, LOCALAPPDATA or temp fixture is untouched", () => {
  const env = { LOCALAPPDATA: "D:\\fixture\\Local", APPDATA: "D:\\fixture\\Roaming", USERPROFILE: "D:\\fixture" };
  const real = realHostPaths({ env, home: "D:\\fixture", tmp: "D:\\fixture\\Temp", ...winOpts });
  assert.deepEqual([real.redirected, real.home, real.localAppData, real.appData, real.tmpdir], [false, "D:\\fixture", "D:\\fixture\\Local", "D:\\fixture\\Roaming", "D:\\fixture\\Temp"]);
  assert.equal(hostRunnerApprovalsPath({ env: { APPDATA: "D:\\fixture\\Roaming" }, platform: "win32" }).startsWith("D:\\fixture\\Roaming"), true);
  assert.equal(darwinKeyFile({ HOME: "/tmp/fixture-home" }, { file: "k" }), path.join("/tmp/fixture-home", "Library", "Application Support", "RightKit", "k"));
});

test("a home passed on purpose wins over a redirected profile", () => {
  const userInfoFn = () => ({ username: "a", homedir: "/Users/a" });
  const env = { HOME: "/Users/a/ClaudeProfiles/p/home" };
  const mac = realHostPaths({ env, platform: "darwin", home: "/tmp/fixture-home", tmp: "/tmp", userInfoFn });
  assert.deepEqual([mac.redirected, mac.home], [false, "/tmp/fixture-home"]);
  const win = realHostPaths({ env: WIN_REDIRECT, home: "D:\\fixture", ...winOpts });
  assert.deepEqual([win.home, win.localAppData, win.appData], ["D:\\fixture", "D:\\fixture\\AppData\\Local", "D:\\fixture\\AppData\\Roaming"]);
});

test("managed roots follow the real profile, not the redirected one", () => {
  const host = realHostPaths({ env: WIN_REDIRECT, home: WIN_REDIRECT.USERPROFILE, ...winOpts });
  const roots = resolveManagedRoots({ env: WIN_REDIRECT, platform: "win32", home: WIN_REDIRECT.USERPROFILE, host, layout: "rustright", windowsControlDefault: "localappdata", isDir: () => false });
  assert.ok(!/ClaudeProfiles/i.test(JSON.stringify(roots)), JSON.stringify(roots));
  assert.equal(roots.controlRoot, "C:\\Users\\adrds\\AppData\\Local\\RustRight\\build-control");
  assert.equal(realHostPaths({ env: WIN_REDIRECT, home: WIN_REDIRECT.USERPROFILE, ...winOpts }).localAppData, "C:\\Users\\adrds\\AppData\\Local");
});

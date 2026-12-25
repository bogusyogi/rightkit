import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import {
  qaAppAlreadyRunningProblems,
  qaKeychainSshReadinessOutcome,
  signingReadinessOutcome,
} from "./f7-class-a-checks.mjs";
import { executeSigningRequest, validateSigningRequest } from "./rightkit-signing-agent.mjs";

const dirs = [];
after(() => { for (const d of dirs) fs.rmSync(d, { recursive: true, force: true }); });
function tree(files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-f7qa-"));
  dirs.push(root);
  for (const [rel, body] of Object.entries(files)) {
    const abs = path.join(root, rel);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, body);
  }
  return { root, files: Object.keys(files) };
}

test("qaAppAlreadyRunningProblems detects already-running processes on Windows and POSIX before compile/QA", () => {
  const t = tree({ "tauri-app-next/rightkit-qa.toml": '[snapshot]\nprocess_names = ["heardright", "HeardRight Helper"]\n' });
  const winHit = qaAppAlreadyRunningProblems({
    platform: "win32",
    ...t,
    spawnSync: () => ({ status: 0, stdout: '"svchost.exe","100","Services"\n"HeardRight.exe","4567","Console"\n' }),
  });
  assert.equal(winHit.length, 1);
  assert.match(winHit[0], /heardright.*already running/);

  const winClean = qaAppAlreadyRunningProblems({
    platform: "win32",
    ...t,
    spawnSync: () => ({ status: 0, stdout: '"svchost.exe","100","Services"\n' }),
  });
  assert.deepEqual(winClean, []);

  const macHit = qaAppAlreadyRunningProblems({
    platform: "darwin",
    ...t,
    spawnSync: () => ({ status: 0, stdout: "/sbin/launchd\n/Applications/HeardRight.app/Contents/MacOS/heardright\n" }),
  });
  assert.equal(macHit.length, 1);

  let called = false;
  const noNames = tree({ "rightkit-qa.toml": '[snapshot]\nexecutable = "x"\n' });
  assert.deepEqual(qaAppAlreadyRunningProblems({ platform: "win32", ...noNames, spawnSync: () => { called = true; return { status: 0, stdout: "" }; } }), []);
  assert.equal(called, false);
});

test("qaKeychainSshReadinessOutcome skips non-mac, no credentials, or interactive Aqua; checks GUI & keychain probe over SSH", async () => {
  const noCreds = tree({ "rightkit-qa.toml": "[snapshot]\nprocess_names = []\n" });
  const withCreds = tree({ "rightkit-qa.toml": '[[snapshot.credentials]]\nservice = "hr"\naccount = "tok"\n' });

  assert.equal((await qaKeychainSshReadinessOutcome({ platform: "win32", env: { SSH_CONNECTION: "1" }, ...withCreds })).notApplicable, true);
  assert.equal((await qaKeychainSshReadinessOutcome({ platform: "darwin", env: { SSH_CONNECTION: "1" }, ...noCreds })).notApplicable, true);
  assert.equal((await qaKeychainSshReadinessOutcome({ platform: "darwin", env: {}, ...withCreds, detectSession: () => ({ guiRunner: false }) })).notApplicable, true);

  const noGui = await qaKeychainSshReadinessOutcome({
    platform: "darwin",
    env: { SSH_CONNECTION: "1 2 3 4" },
    ...withCreds,
    detectSession: () => ({ guiRunner: true }),
    requireGui: () => { throw Object.assign(new Error("no gui session"), { code: "MAC_SIGNING_NO_GUI_SESSION" }); },
    probeAgent: async () => ({ ok: true, keychainOk: true }),
  });
  assert.equal(noGui.status, "fail");
  assert.equal(noGui.code, "MAC_SIGNING_NO_GUI_SESSION");

  const locked = await qaKeychainSshReadinessOutcome({
    platform: "darwin",
    env: { SSH_CONNECTION: "1 2 3 4" },
    ...withCreds,
    detectSession: () => ({ guiRunner: true }),
    requireGui: () => {},
    probeAgent: async () => ({ ok: true, hasDeveloperId: true, keychainOk: false, detail: "keychain locked" }),
  });
  assert.equal(locked.status, "fail");
  assert.equal(locked.code, "MAC_QA_KEYCHAIN_UNREADABLE");

  const pass = await qaKeychainSshReadinessOutcome({
    platform: "darwin",
    env: { SSH_CONNECTION: "1 2 3 4" },
    ...withCreds,
    detectSession: () => ({ guiRunner: true }),
    requireGui: () => {},
    probeAgent: async () => ({ ok: true, hasDeveloperId: true, keychainOk: true }),
  });
  assert.equal(pass.status, "pass");
});

test("signingReadinessOutcome evaluates signing-agent probe booleans on release tier", async () => {
  const noId = await signingReadinessOutcome({
    platform: "darwin",
    tier: "release",
    hasMacTarget: true,
    checkHealth: async () => ({ ok: true, hasDeveloperId: false, keychainOk: true }),
  });
  assert.equal(noId.status, "fail");
  assert.equal(noId.code, "MAC_SIGNING_AGENT_UNHEALTHY");

  const healthy = await signingReadinessOutcome({
    platform: "darwin",
    tier: "release",
    hasMacTarget: true,
    checkHealth: async () => ({ ok: true, hasDeveloperId: true, keychainOk: true }),
  });
  assert.equal(healthy.status, "pass");
});

test("rightkit-signing-agent validates and executes probe requests without leaking secrets", () => {
  const token = "a".repeat(64);
  const valid = validateSigningRequest({ schema: 1, token, type: "probe", profile: "notary-hr" }, { roots: [] });
  assert.equal(valid.type, "probe");
  assert.throws(() => validateSigningRequest({ schema: 1, token, type: "probe", profile: "../bad" }, { roots: [] }));
  assert.throws(() => validateSigningRequest({ schema: 1, token, type: "probe", extra: 1 }, { roots: [] }));

  const res = executeSigningRequest(valid, {
    home: "/Users/test",
    run: (cmd, args) => {
      if (cmd === "/usr/bin/security" && args[0] === "find-identity") {
        return { status: 0, stdout: '  1) ABC "Developer ID Application: Test (TEAM)"\n     1 valid identities found\n', stderr: "" };
      }
      if (cmd === "/usr/bin/security" && args[0] === "show-keychain-info") return { status: 0, stdout: "", stderr: "" };
      if (cmd === "/usr/bin/security" && args[0] === "find-generic-password") return { status: 0, stdout: "SECRET_SHOULD_NOT_LEAK", stderr: "" };
      if (cmd === "/usr/bin/xcrun") return { status: 0, stdout: "{}", stderr: "" };
      return { status: 1, stdout: "", stderr: "" };
    },
  });
  assert.deepEqual(res, { schema: 1, ok: true, hasDeveloperId: true, keychainOk: true, notaryOk: true });

  // A stored profile Apple refuses is not confirmed; the pinned identity and updater key are answered without reading the key.
  const calls = [];
  const asked = validateSigningRequest({ schema: 1, token, type: "probe", profile: "notary-hr", identity: "Developer ID Application: Other (TEAM)", updaterKey: true }, { roots: [] });
  const refused = executeSigningRequest(asked, {
    home: "/Users/test", username: "tester",
    run: (cmd, args) => {
      calls.push([cmd, ...args]);
      if (args[0] === "find-identity") return { status: 0, stdout: '  1) ABC "Developer ID Application: Test (TEAM)"\n', stderr: "" };
      if (cmd === "/usr/bin/xcrun") return { status: 1, stdout: "", stderr: "HTTP status code: 401" };
      return { status: args[0] === "find-generic-password" ? 44 : 0, stdout: "", stderr: "" };
    },
  });
  assert.equal(refused.notaryOk, false);
  assert.equal(refused.identityOk, false);
  assert.equal(refused.updaterKeyOk, false);
  assert.ok(calls.every((call) => !call.includes("-w")));
  assert.throws(() => validateSigningRequest({ schema: 1, token, type: "probe", updaterKey: "yes" }, { roots: [] }));
});

test("NN-30: smol-toml load failures are rethrown, genuine TOML parse errors are not load errors", async () => {
  const { TomlLoadError, loadTomlParse, rethrowIfTomlLoadError } = await import("./toml-parser.mjs");
  const loadFailure = new TomlLoadError(new Error("Cannot find module 'smol-toml'"));
  assert.match(loadFailure.message, /smol-toml could not be loaded: Cannot find module/);
  assert.throws(() => rethrowIfTomlLoadError(loadFailure), (e) => e === loadFailure);
  const parse = loadTomlParse();
  let parseError;
  try { parse("this is = = not toml"); } catch (e) { parseError = e; }
  assert.ok(parseError, "smol-toml rejects malformed TOML");
  assert.doesNotThrow(() => rethrowIfTomlLoadError(parseError));
  assert.equal(parse('name = "x"').name, "x");
});

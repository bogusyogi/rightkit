import assert from "node:assert/strict";
import test from "node:test";
import { CODESIGN_LIMIT_MS, CODESIGN_TIMEOUT_EXIT, runMacCodesignCommands } from "./macos-signing-session.mjs";

test("a codesign that does not finish within its limit is stopped and reported as status 124 with the reason named", () => {
  const calls = [];
  // A stand-in process table: the session probes answer Aqua, and codesign never ends (the spawn stops it at its limit).
  const run = (command, args, options) => {
    calls.push({ command, options });
    if (command === "/bin/launchctl") return { status: 0, stdout: "Aqua\n", stderr: "" };
    if (command === "/usr/bin/security") return { status: 0, stdout: "", stderr: "" };
    return { status: null, signal: "SIGTERM", stdout: "", stderr: "", error: Object.assign(new Error("spawnSync codesign ETIMEDOUT"), { code: "ETIMEDOUT" }) };
  };
  const results = runMacCodesignCommands([["--sign", "stand-in-identity", "/stand-in/App.app"], ["--verify", "/stand-in/App.app"]], { run, env: {} });
  const signing = calls.find((call) => call.command === "codesign");
  assert.equal(signing.options.timeout, CODESIGN_LIMIT_MS, "the codesign call carries the limit");
  assert.equal(CODESIGN_LIMIT_MS, 10 * 60 * 1000);
  assert.equal(results.length, 1, "the first timed-out call stops the list");
  assert.equal(results[0].status, CODESIGN_TIMEOUT_EXIT);
  assert.equal(CODESIGN_TIMEOUT_EXIT, 124);
  assert.match(results[0].stderr, /codesign did not finish within 600 s and was stopped \(--sign\)/);
});

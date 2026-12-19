import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { desktopSessionRun, overSsh, runRequest } from "./desktop-session-run.mjs";
import { windowsSigningContext, WindowsSigningTokenError } from "./sign-windows.mjs";

test("an SSH session is recognised by its OpenSSH variables", () => {
  assert.equal(overSsh({ SSH_CONNECTION: "10.0.0.2 5 10.0.0.3 22" }), true);
  assert.equal(overSsh({ SSH_CLIENT: "x" }), true);
  assert.equal(overSsh({}), false);
});

test("a command runs as a one-off /IT task in the desktop session and returns its result; the task is deleted", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-desk-test-"));
  const calls = [];
  const run = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "/run") {
      const dir = fs.readdirSync(tmp).map((d) => path.join(tmp, d))[0];
      const req = JSON.parse(fs.readFileSync(path.join(dir, "request.json"), "utf8"));
      assert.deepEqual([req.cmd, req.args, req.env], ["signtool.exe", ["sign", "a.exe"], { Path: "C:\\az;C:\\bin" }]);
      fs.writeFileSync(req.out, JSON.stringify({ status: 0, stdout: "Successfully signed", stderr: "" }));
    }
    return { status: 0, stdout: "", stderr: "" };
  };
  const r = desktopSessionRun("signtool.exe", ["sign", "a.exe"], { env: { Path: "C:\\az;C:\\bin" }, timeout: 1000 }, { run, tmp, sleep: () => {} });
  assert.equal(r.status, 0);
  assert.equal(r.stdout, "Successfully signed");
  const create = calls.find((c) => c[1] === "/create");
  assert.ok(create.includes("/it"), "the task runs only in the interactive desktop session");
  // Measured on the Dell (Windows Terminal is the default terminal): powershell.exe as the task's program opened one
  // visible window per call, three calls three windows; under conhost --headless the same three calls opened none.
  const tr = create[create.indexOf("/tr") + 1];
  assert.match(tr, /^conhost\.exe --headless powershell\.exe /, "the task's console has no window");
  assert.doesNotMatch(tr, /^powershell/);
  assert.ok(calls.some((c) => c[1] === "/delete"), "the task is deleted");
  assert.deepEqual(fs.readdirSync(tmp), [], "the request folder is removed");
  fs.rmSync(tmp, { recursive: true, force: true });
});

test("no result before the deadline is a timeout that names the missing desktop session", () => {
  let t = 0;
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-desk-test-"));
  const r = desktopSessionRun("az", [], { timeout: 10 }, { run: () => ({ status: 0 }), tmp, sleep: () => { t += 100000; }, now: () => t });
  assert.equal(r.error.code, "ETIMEDOUT");
  assert.match(r.error.message, /signed in at the Windows desktop/);
  fs.rmSync(tmp, { recursive: true, force: true });
});

test("the task side writes the command's result, even when the command cannot start", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-desk-test-"));
  const req = path.join(dir, "request.json");
  const out = path.join(dir, "result.json");
  fs.writeFileSync(req, JSON.stringify({ cmd: "x", args: [], path: null, timeout: 1000, out }));
  runRequest(req, { run: () => { throw new Error("spawn failed"); } });
  assert.match(JSON.parse(fs.readFileSync(out, "utf8")).error, /spawn failed/);
  runRequest(req, { run: () => ({ status: 3, stdout: "o", stderr: "e" }) });
  assert.deepEqual(JSON.parse(fs.readFileSync(out, "utf8")), { status: 3, stdout: "o", stderr: "e" });
  fs.rmSync(dir, { recursive: true, force: true });
});

test("over SSH on Windows the signing context runs its tools in the desktop session; otherwise directly", () => {
  const used = [];
  const desktopRun = () => { used.push("desktop"); return { status: 1, stdout: "", stderr: "x" }; };
  const env = { SSH_CONNECTION: "a b c d", PATH: "C:\\bin", LOCALAPPDATA: "C:\\L" };
  windowsSigningContext({ processEnv: env, platform: "win32", desktopRun, userEnvReader: () => null, quiet: true }).checkToken();
  assert.deepEqual(used, ["desktop"]);
  windowsSigningContext({ processEnv: { PATH: "C:\\bin" }, platform: "win32", desktopRun, run: () => { used.push("direct"); return { status: 1 }; }, userEnvReader: () => null, quiet: true }).checkToken();
  assert.deepEqual(used, ["desktop", "direct"]);
});

test("a missing logon session is reported as such, not as an expired sign-in", () => {
  const e = new WindowsSigningTokenError("az account get-access-token exit 1: ERROR: ... Error code: -2147023888");
  assert.match(e.message, /no Windows desktop logon session/);
  assert.doesNotMatch(e.message, /az login/);
  const other = new WindowsSigningTokenError("az account get-access-token exit 1: ERROR: Please run 'az login' to setup account.");
  assert.doesNotMatch(other.message, /az login/, "az's own hint is stripped and the message never tells anyone to sign in");
  assert.match(other.message, /almost never the cause/);
  assert.match(other.message, /ClaudeProfiles/);
});
test("the caller's environment changes reach the task, except SSH variables", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-desk-test-"));
  let sent;
  const run = (cmd, args) => {
    if (args[0] === "/run") {
      const dir = fs.readdirSync(tmp).map((d) => path.join(tmp, d))[0];
      const req = JSON.parse(fs.readFileSync(path.join(dir, "request.json"), "utf8"));
      sent = req.env;
      fs.writeFileSync(req.out, JSON.stringify({ status: 0, stdout: "", stderr: "" }));
    }
    return { status: 0, stdout: "", stderr: "" };
  };
  desktopSessionRun("az", [], { env: { PATH: "C:\\az", AZURE_CONFIG_DIR: "C:\\cfg", SSH_CONNECTION: "a b c d" }, timeout: 1000 }, { run, tmp, sleep: () => {} });
  assert.equal(sent.AZURE_CONFIG_DIR, "C:\\cfg");
  assert.equal(sent.PATH, "C:\\az");
  assert.equal("SSH_CONNECTION" in sent, false);
  fs.rmSync(tmp, { recursive: true, force: true });
});
test("runRequest runs the command with the request's environment over its own", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-desk-test-"));
  const req = path.join(dir, "request.json");
  const out = path.join(dir, "result.json");
  fs.writeFileSync(req, JSON.stringify({ cmd: "az", args: [], env: { AZURE_CONFIG_DIR: "x" }, timeout: 1000, out }));
  let seen;
  runRequest(req, { run: (cmd, args, opts) => { seen = opts.env; return { status: 0, stdout: "", stderr: "" }; } });
  assert.equal(seen.AZURE_CONFIG_DIR, "x");
  fs.rmSync(dir, { recursive: true, force: true });
});
test("on the deadline the task is ended before it is deleted", () => {
  let t = 0;
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-desk-test-"));
  const calls = [];
  desktopSessionRun("az", [], { timeout: 10 }, { run: (cmd, args) => { calls.push(args); return { status: 0, stdout: "", stderr: "" }; }, tmp, sleep: () => { t += 100000; }, now: () => t });
  const end = calls.findIndex((args) => args[0] === "/end");
  const del = calls.findIndex((args) => args[0] === "/delete");
  assert.ok(end >= 0 && end < del, "/end precedes /delete");
  assert.deepEqual(calls[end], ["/end", "/tn", calls[del][2]]);
  fs.rmSync(tmp, { recursive: true, force: true });
});
test("reading the user environment never runs through the desktop-session task", () => {
  const used = [];
  const desktopRun = (cmd) => { used.push(cmd); return { status: 1, stdout: "", stderr: "" }; };
  const ctx = windowsSigningContext({ processEnv: { SSH_CONNECTION: "a b c d", PATH: "C:\\bin" }, platform: "win32", desktopRun, exists: () => false, quiet: true });
  ctx.env("LOCALAPPDATA");
  assert.equal(used.includes("powershell"), false);
});

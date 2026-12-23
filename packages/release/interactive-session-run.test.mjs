import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runInInteractiveSession, SESSION_WRAPPER, sessionTaskXml } from "./interactive-session-run.mjs";

test("the session task is registered from XML at normal priority and returns the command's exit code", async () => {
  const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-session-"));
  const calls = [];
  let definition = "";
  const run = (_program, args) => {
    calls.push(args[0]);
    if (args[0] === "/Create") {
      assert.ok(!args.includes("/TR"), "/TR would register below-normal priority");
      const bytes = fs.readFileSync(args[args.indexOf("/XML") + 1]);
      assert.deepEqual([...bytes.subarray(0, 2)], [0xff, 0xfe], "schtasks needs UTF-16 with a byte order mark");
      definition = bytes.toString("utf16le");
    }
    if (args[0] === "/Run") fs.writeFileSync(path.join(stateDir, fs.readdirSync(stateDir)[0], "exit.txt"), "7");
    return { status: 0 };
  };
  const result = await runInInteractiveSession({ stateDir, timeoutMs: 1000, command: ["gate", "build"] }, { run, platform: "win32", user: "R&D", write: () => {} });
  assert.equal(result.code, 7);
  assert.match(definition, /<Priority>5<\/Priority>/);
  assert.match(definition, /<LogonType>InteractiveToken<\/LogonType><RunLevel>LeastPrivilege<\/RunLevel>/);
  assert.match(definition, /<UserId>R&#38;D<\/UserId>/);
  assert.deepEqual(calls, ["/Create", "/Run", "/End", "/Delete"]);
  assert.deepEqual(fs.readdirSync(stateDir), [], "the job folder is removed");
  fs.rmSync(stateDir, { recursive: true, force: true });
});

test("a state folder that could break out of the task's command line is refused", () => {
  assert.throws(() => sessionTaskXml('D:\\a" & calc "\\run.ps1', "u"), /must not contain a quote/);
});

test("a command that writes to stderr runs to its end and gives its own exit code", { skip: process.platform !== "win32" && "Windows PowerShell" }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "session-wrapper-"));
  try {
    fs.writeFileSync(path.join(dir, "run.ps1"), Array.isArray(SESSION_WRAPPER) ? SESSION_WRAPPER.join("\r\n") : SESSION_WRAPPER);
    const script = "console.error('one'); console.error('two'); console.log('three'); process.exitCode = 3";
    fs.writeFileSync(path.join(dir, "say.mjs"), script);
    fs.writeFileSync(path.join(dir, "job.json"), JSON.stringify({ command: process.execPath, args: [path.join(dir, "say.mjs")] }));
    spawnSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(dir, "run.ps1")], { windowsHide: true });
    assert.equal(fs.readFileSync(path.join(dir, "exit.txt"), "utf8").trim(), "3");
    assert.match(fs.readFileSync(path.join(dir, "output.log"), "utf16le") + fs.readFileSync(path.join(dir, "output.log"), "utf8"), /three/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

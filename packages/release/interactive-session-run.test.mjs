import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runInInteractiveSession, sessionTaskXml } from "./interactive-session-run.mjs";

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

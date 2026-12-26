import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { aquaQaPlist, macSessionTmp, runInMacAquaSession, shouldUseAquaQaRunner } from "./macos-aqua-runner.mjs";

const cleanup = [];
after(() => { for (const d of cleanup) fs.rmSync(d, { recursive: true, force: true }); });

test("shouldUseAquaQaRunner enables Aqua LaunchAgent execution only on darwin outside interactive Aqua sessions", () => {
  assert.equal(shouldUseAquaQaRunner({ platform: "win32", env: { SSH_CONNECTION: "1" } }), false);
  assert.equal(shouldUseAquaQaRunner({ platform: "linux", env: { SSH_CONNECTION: "1" } }), false);
  assert.equal(shouldUseAquaQaRunner({ platform: "darwin", env: { SSH_CONNECTION: "1" }, detectSession: () => ({ guiRunner: true }) }), true);
  assert.equal(shouldUseAquaQaRunner({ platform: "darwin", env: {}, detectSession: () => ({ guiRunner: false }) }), false);
  const throwUnknown = () => { throw Object.assign(new Error("unknown"), { code: "MAC_SIGNING_SESSION_UNKNOWN" }); };
  assert.equal(shouldUseAquaQaRunner({ platform: "darwin", env: { SSH_TTY: "/dev/ttys001" }, detectSession: throwUnknown }), true);
  assert.equal(shouldUseAquaQaRunner({ platform: "darwin", env: {}, detectSession: throwUnknown }), false);
});

test("aquaQaPlist renders Aqua Background LaunchAgent plist with --exec spec", () => {
  const plist = aquaQaPlist({
    label: "dev.rightkit.qa-runner.test",
    node: "/usr/local/bin/node",
    runnerScript: "/opt/rk/macos-aqua-runner.mjs",
    specPath: "/tmp/spec.json",
    stdoutPath: "/tmp/stdout.log",
    stderrPath: "/tmp/stderr.log",
    home: "/Users/adrian",
  });
  assert.match(plist, /<key>LimitLoadToSessionType<\/key><string>Aqua<\/string>/);
  assert.match(plist, /<key>ProcessType<\/key><string>Background<\/string>/);
  assert.match(plist, /<string>--exec<\/string><string>\/tmp\/spec\.json<\/string>/);
});

test("runInMacAquaSession bootstraps into gui/<uid>, captures exit/stdout/stderr, and always tears down via bootout", () => {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "rk-aqua-test-"));
  cleanup.push(tmpRoot);
  const calls = [];
  let workDirSeen = null;

  const res = runInMacAquaSession({
    command: "/opt/rightkit-qa",
    args: ["run", "--config", "rightkit-qa.toml"],
    cwd: "/Volumes/D/claude/app",
    env: { RIGHT_RELEASE_QA_STAGE: "installed", SECRET_SHOULD_STAY_OUT_OF_PLIST: "tok" },
    label: "dev.rightkit.qa-runner.42",
    uid: 501,
    home: "/Users/adrian",
    tmpRoot,
    pollMs: 1,
    sleep: () => {},
    run: (cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "/bin/launchctl" && args[0] === "print") return { status: 0, stdout: "", stderr: "" };
      if (cmd === "/bin/launchctl" && args[0] === "bootstrap") {
        const plistPath = args[2];
        workDirSeen = path.dirname(plistPath);
        const plistText = fs.readFileSync(plistPath, "utf8");
        assert.doesNotMatch(plistText, /tok/, "env secrets stay out of plist");
        const spec = JSON.parse(fs.readFileSync(path.join(workDirSeen, "spec.json"), "utf8"));
        assert.equal(spec.command, "/opt/rightkit-qa");
        assert.equal(spec.env.SECRET_SHOULD_STAY_OUT_OF_PLIST, "tok");
        fs.writeFileSync(path.join(workDirSeen, "stdout.log"), "PASS\n");
        fs.writeFileSync(path.join(workDirSeen, "stderr.log"), "ok\n");
        fs.writeFileSync(spec.exitFile, JSON.stringify({ status: 0, signal: null, error: null }));
        return { status: 0, stdout: "", stderr: "" };
      }
      if (cmd === "/bin/launchctl" && args[0] === "bootout") return { status: 0, stdout: "", stderr: "" };
      return { status: 1, stdout: "", stderr: "unexpected" };
    },
  });

  assert.equal(res.status, 0);
  assert.equal(res.stdout, "PASS\n");
  assert.equal(res.stderr, "ok\n");
  assert.deepEqual(calls.map((c) => c[1][0]), ["print", "bootstrap", "bootout"]);
  assert.equal(fs.existsSync(workDirSeen), false, "workDir cleaned up after bootout");

  const failRes = runInMacAquaSession({
    command: "/opt/rightkit-qa",
    args: ["run"],
    uid: 501,
    tmpRoot,
    pollMs: 1,
    sleep: () => {},
    run: (cmd, args) => (args[0] === "print" ? { status: 0 } : { status: 1, stderr: "permission denied" }),
  });
  assert.equal(failRes.status, 1);
  assert.match(failRes.stderr, /permission denied/);
  assert.deepEqual(fs.readdirSync(tmpRoot), [], "no leftover temp directories on bootstrap failure");
});

test("the session's files go to the user's system temp folder, whatever TMPDIR says", () => {
  const run = (command, args) => { assert.deepEqual([command, args], ["/usr/bin/getconf", ["DARWIN_USER_TEMP_DIR"]]); return { stdout: "/var/folders/fake/T/\n" }; };
  assert.equal(macSessionTmp({ run, platform: "darwin" }), "/var/folders/fake/T/");
  assert.equal(macSessionTmp({ run: () => ({ stdout: "" }), platform: "darwin" }), os.tmpdir());
  assert.equal(macSessionTmp({ run: () => assert.fail("no command off macOS"), platform: "linux" }), os.tmpdir());
});

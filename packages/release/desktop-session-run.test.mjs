import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { desktopSessionRun, overSsh, runRequest } from "./desktop-session-run.mjs";
import { windowsSigningContext, WindowsSigningCredentialError } from "./sign-windows.mjs";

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

test("the signing context never runs its tools in the desktop session: SSH, a redirected profile and the desktop all sign the same way", () => {
  const used = [];
  const run = () => { used.push("direct"); return { status: 0, stdout: "", stderr: "" }; };
  const env = { SSH_CONNECTION: "a b c d", PATH: "C:\\bin", LOCALAPPDATA: "C:\\L" };
  windowsSigningContext({ processEnv: env, platform: "win32", run, userEnvReader: () => null, quiet: true }).run("signtool.exe", ["verify"]);
  assert.deepEqual(used, ["direct"]);
  assert.equal(typeof windowsSigningContext({ processEnv: env, platform: "win32", userEnvReader: () => null, quiet: true }).checkToken, "undefined", "no az token check is left");
});

test("a missing or expired signer credential is named as it is, with no sign-in asked for", () => {
  const e = new WindowsSigningCredentialError(["AZURE_TENANT_ID is not set (x)", "the orthic-dell-artifact-signer certificate expired on 2026-01-01 (3 day(s) ago): create a new one"]);
  assert.equal(e.code, "SIGN_WINDOWS_CREDENTIAL_UNAVAILABLE");
  assert.match(e.message, /AZURE_TENANT_ID is not set/);
  assert.match(e.message, /expired on 2026-01-01/);
  assert.doesNotMatch(e.message, /az login/);
  assert.match(e.message, /nobody signs in for it/);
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

test("Windows installed QA over SSH routes the GUI rightkit-qa runner through desktopSessionRun (symmetric with macOS Aqua runner)", async () => {
  const { shouldUseWindowsDesktopQaRunner } = await import("./release-qa-command.mjs");
  assert.equal(shouldUseWindowsDesktopQaRunner({ platform: "win32", env: { SSH_CONNECTION: "10.0.0.2 5 10.0.0.3 22" } }), true);
  assert.equal(shouldUseWindowsDesktopQaRunner({ platform: "win32", env: {} }), false);
  assert.equal(shouldUseWindowsDesktopQaRunner({ platform: "darwin", env: { SSH_CONNECTION: "10.0.0.2 5 10.0.0.3 22" } }), false);
  const qaSource = fs.readFileSync(new URL("./release-qa-command.mjs", import.meta.url), "utf8").split("\n").filter((l) => !/^\s*\/\//.test(l)).join("\n");
  assert.match(qaSource, /\bdesktopSessionRun\b/, "release-qa-command.mjs must wire desktopSessionRun for Windows SSH GUI QA");
});

test("FROZEN_V2: Windows SSH updater credential status and exec both route through desktopSessionRun and forward captured output", async () => {
  const { HOST_ROWS } = await import("./admission-host.mjs");
  const { execWithUpdaterCredential } = await import("./protected-credentials.mjs");
  const row = HOST_ROWS.find((r) => r.id === "host-updater-credential");
  const target = { updater: { artifacts: [{ file: "App.nsis.zip", signature: "App.nsis.zip.sig" }] } };
  const providerFn = () => ({ file: "C:\\Tools\\rightkit-credentials.exe", managed: true });
  const statusDesktop = [];
  const sshRes = row.run({
    platform: "win", hostPlatform: "win32", target, updaterCredentialProvider: providerFn,
    env: { SSH_CONNECTION: "10.0.0.2 5 10.0.0.3 22" },
    desktopRun: (cmd, args) => { statusDesktop.push([cmd, args[0], args[2]]); return { status: 0, stdout: JSON.stringify({ present: true }), stderr: "" }; },
    spawn: () => { throw new Error("host-updater-credential must not spawn directly over Windows SSH"); },
  });
  assert.equal(sshRes, undefined);
  assert.deepEqual(statusDesktop, [["C:\\Tools\\rightkit-credentials.exe", "status", "rightsuite-updater-key"]]);
  const localSpawns = [];
  const localRes = row.run({
    platform: "win", hostPlatform: "win32", target, updaterCredentialProvider: providerFn,
    env: {}, processEnv: {},
    desktopRun: () => { throw new Error("must not use desktopRun outside SSH"); },
    spawn: (cmd, args) => { localSpawns.push([cmd, args[0]]); return { status: 0, stdout: JSON.stringify({ present: true }), stderr: "" }; },
  });
  assert.equal(localRes, undefined);
  assert.equal(localSpawns.length, 1);

  const execDesktop = [];
  const out = [];
  const err = [];
  const execRes = execWithUpdaterCredential(
    "C:\\nodejs\\node.exe",
    ["C:\\pnpm.cjs", "exec", "tauri", "signer", "sign", "C:\\app\\App.nsis.zip"],
    {
      hostPlatform: "win32", provider: "C:\\Tools\\rightkit-credentials.exe", account: "adrds", cwd: "C:\\app",
      env: { SSH_CONNECTION: "10.0.0.2 5 10.0.0.3 22", PATH: "C:\\bin" },
      desktopRun: (cmd, argv, opts) => { execDesktop.push({ cmd, head: argv.slice(0, 7), cwd: opts.cwd, pw: opts.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD }); return { status: 0, stdout: "signed ok\n", stderr: "provider note\n" }; },
      stdout: { write: (s) => out.push(s) }, stderr: { write: (s) => err.push(s) },
    },
  );
  assert.equal(execRes.status, 0);
  assert.deepEqual(execDesktop, [{
    cmd: "C:\\Tools\\rightkit-credentials.exe",
    head: ["exec", "--namespace", "rightsuite-updater-key", "--account", "adrds", "--env", "TAURI_SIGNING_PRIVATE_KEY"],
    cwd: "C:\\app", pw: "",
  }]);
  assert.deepEqual(out, ["signed ok\n"]);
  assert.deepEqual(err, ["provider note\n"]);

  const directRuns = [];
  execWithUpdaterCredential("C:\\nodejs\\node.exe", ["--version"], {
    hostPlatform: "win32", provider: "C:\\Tools\\rightkit-credentials.exe", account: "adrds", cwd: "C:\\app",
    env: { PATH: "C:\\bin" },
    run: (cmd, argv) => { directRuns.push([cmd, argv[0]]); return { status: 0 }; },
    desktopRun: () => { throw new Error("must not use desktopRun outside SSH"); },
  });
  assert.equal(directRuns.length, 1);
});

test("FROZEN_V2: runQa forwards stageEnv (deps.env) to shouldUseWindowsDesktopQaRunner rather than global process.env", async () => {
  const { spawnSync } = await import("node:child_process");
  const { runQa } = await import("./release-qa-command.mjs");
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-win-qa-env-"));
  const prevSsh = process.env.SSH_CONNECTION;
  try {
    const aux = path.join(tmp, "aux");
    const repo = path.join(tmp, "repo");
    fs.mkdirSync(aux, { recursive: true });
    fs.mkdirSync(repo, { recursive: true });
    fs.writeFileSync(path.join(aux, "release-qa-floor.json"), JSON.stringify({ schema: 1, version: 1, runner: "rightkit-qa", stages: { installed: { required: ["smoke.launch"] } } }));
    const runnerFile = path.join(aux, "rightkit-qa.exe");
    fs.writeFileSync(runnerFile, "stub");
    const git = (...a) => { const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", ...a], { cwd: repo, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); return r.stdout.trim(); };
    git("init", "-q", "-b", "main");
    git("remote", "add", "origin", "https://github.com/bogusyogi/example-app.git");
    fs.writeFileSync(path.join(repo, ".gitignore"), ".right-release/\n");
    fs.writeFileSync(path.join(repo, "rightkit-qa.toml"), "");
    const configPath = path.join(repo, "right-release.config.json");
    fs.writeFileSync(configPath, JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", qa: { version: "1", config: "rightkit-qa.toml", installed: false, checks: { "smoke.launch": ["app.launch"] } } }));
    git("add", "-A");
    git("commit", "-q", "-m", "init (#1)");
    const head = git("rev-parse", "HEAD");
    const releaseId = "demo-1.0.0-" + head.slice(0, 8);
    const baseDeps = {
      quiet: true, hostPlatform: "win32", floorDir: aux, policyBundleDigest: "b".repeat(64),
      credentialStore: { read: () => "unit-test-key" }, runnerFile,
      verifySealedRelease: () => ({ sealedDir: aux, manifest: { commit: head, files: [{ name: "Demo.exe", sha256: "a".repeat(64), sizeBytes: 3 }] } }),
    };
    delete process.env.SSH_CONNECTION;
    const desktopCalls = [];
    await runQa({
      stage: "installed", platform: "win", releaseIdArg: releaseId, configPath,
      deps: { ...baseDeps, env: { SSH_CONNECTION: "10.0.0.2 5 10.0.0.3 22" }, desktopSessionRun: (cmd, argv) => { desktopCalls.push([cmd, argv[0]]); return { status: 0, stdout: "", stderr: "" }; } },
    });
    assert.equal(desktopCalls.length, 1, "deps.env SSH_CONNECTION must trigger desktopSessionRun even when process.env lacks SSH_CONNECTION");
    process.env.SSH_CONNECTION = "10.0.0.9 1 10.0.0.10 22";
    await runQa({
      stage: "installed", platform: "win", releaseIdArg: releaseId, configPath,
      deps: { ...baseDeps, env: {}, desktopSessionRun: () => { throw new Error("empty deps.env must not read SSH_CONNECTION from global process.env"); } },
    });
  } finally {
    if (prevSsh === undefined) delete process.env.SSH_CONNECTION; else process.env.SSH_CONNECTION = prevSsh;
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

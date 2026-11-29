// Ephemeral LaunchAgent runner for executing macOS commands (such as rightkit-qa) inside the logged-in
// Aqua GUI session when invoked over SSH or another non-Aqua security session, so keychain items and GUI
// surfaces are accessible without opening an interactive Mac chat or visible terminal window.
import { randomUUID } from "node:crypto";
import * as fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync as backgroundSpawnSync } from "./background-process.mjs";
import { detectMacSigningSession } from "./macos-signing-session.mjs";
import { requireMacGuiSession } from "./signing-agent-install.mjs";

const CAPTURE = { encoding: "utf8", stdio: "pipe", shell: false, timeout: 10000 };
const xml = (value) => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&apos;");
function sleepMs(ms) { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); }

/**
 * True on macOS when the caller is NOT in an unlocked Aqua security session (e.g., SSH session),
 * so commands needing Aqua login-keychain credentials must be bootstrapped into gui/<uid>.
 */
export function shouldUseAquaQaRunner({
  platform = process.platform,
  env = process.env,
  detectSession = detectMacSigningSession,
  run = backgroundSpawnSync,
} = {}) {
  if (platform !== "darwin") return false;
  try {
    return detectSession({ env, run })?.guiRunner === true;
  } catch (error) {
    if (error?.code === "MAC_SIGNING_SESSION_UNKNOWN") {
      return Boolean(env?.SSH_CONNECTION || env?.SSH_CLIENT || env?.SSH_TTY);
    }
    return false;
  }
}

/** Build a private LaunchAgent plist that runs this module's `--exec <specPath>` inside Aqua. */
export function aquaQaPlist({
  label,
  node = process.execPath,
  runnerScript = fileURLToPath(import.meta.url),
  specPath,
  stdoutPath,
  stderrPath,
  home = os.homedir(),
} = {}) {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>${xml(label)}</string>
<key>ProgramArguments</key><array><string>${xml(node)}</string><string>${xml(runnerScript)}</string><string>--exec</string><string>${xml(specPath)}</string></array>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>ProcessType</key><string>Background</string>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><false/>
<key>Umask</key><integer>63</integer>
<key>EnvironmentVariables</key><dict><key>HOME</key><string>${xml(home)}</string></dict>
<key>StandardOutPath</key><string>${xml(stdoutPath)}</string>
<key>StandardErrorPath</key><string>${xml(stderrPath)}</string>
</dict></plist>
`;
}

/**
 * Bootstrap an ephemeral Aqua LaunchAgent for a single command invocation, wait for completion,
 * capture stdout/stderr/exit status, and tear down the job cleanly on exit or error.
 */
export function runInMacAquaSession({
  command,
  args = [],
  cwd = process.cwd(),
  env = process.env,
  label = `dev.rightkit.qa-runner.${process.pid}.${randomUUID().slice(0, 8)}`,
  uid = process.getuid?.(),
  home = env?.HOME || os.homedir(),
  timeoutMs = 15 * 60 * 1000,
  pollMs = 150,
  run = backgroundSpawnSync,
  io = fs,
  tmpRoot = os.tmpdir(),
  now = Date.now,
  sleep = sleepMs,
  runnerScript = fileURLToPath(import.meta.url),
  node = process.execPath,
} = {}) {
  requireMacGuiSession({ run, uid });
  const workDir = path.join(tmpRoot, `rk-aqua-qa-${process.pid}-${randomUUID().slice(0, 8)}`);
  io.mkdirSync(workDir, { recursive: true, mode: 0o700 });
  const specPath = path.join(workDir, "spec.json");
  const exitPath = path.join(workDir, "exit.json");
  const stdoutPath = path.join(workDir, "stdout.log");
  const stderrPath = path.join(workDir, "stderr.log");
  const plistPath = path.join(workDir, `${label}.plist`);

  const cleanEnv = {};
  for (const [k, v] of Object.entries(env ?? {})) {
    if (typeof v === "string") cleanEnv[k] = v;
  }
  io.writeFileSync(specPath, JSON.stringify({ command, args, cwd, env: cleanEnv, exitFile: exitPath }), { mode: 0o600 });
  io.writeFileSync(stdoutPath, "", { mode: 0o600 });
  io.writeFileSync(stderrPath, "", { mode: 0o600 });
  io.writeFileSync(plistPath, aquaQaPlist({ label, node, runnerScript, specPath, stdoutPath, stderrPath, home }), { mode: 0o600 });

  let bootstrapped = false;
  try {
    let boot = run("/bin/launchctl", ["bootstrap", `gui/${uid}`, plistPath], CAPTURE);
    for (let attempt = 0; attempt < 5 && !boot.error && boot.status === 5; attempt += 1) {
      sleep(200);
      boot = run("/bin/launchctl", ["bootstrap", `gui/${uid}`, plistPath], CAPTURE);
    }
    if (boot.error || boot.status !== 0) {
      const why = String(boot.stderr ?? boot.error?.message ?? `exit ${boot.status}`).trim();
      return {
        status: boot.status ?? 1,
        signal: null,
        stdout: "",
        stderr: `Failed to bootstrap macOS Aqua QA runner (gui/${uid}): ${why}\n`,
        error: boot.error ?? new Error(`launchctl bootstrap failed (${boot.status})`),
      };
    }
    bootstrapped = true;

    const deadline = now() + timeoutMs;
    let exitDoc = null;
    while (now() <= deadline) {
      if (io.existsSync(exitPath)) {
        try {
          exitDoc = JSON.parse(io.readFileSync(exitPath, "utf8"));
          break;
        } catch { /* retry once atomic write completes */ }
      }
      sleep(pollMs);
    }
    const stdout = io.existsSync(stdoutPath) ? io.readFileSync(stdoutPath, "utf8") : "";
    const stderr = io.existsSync(stderrPath) ? io.readFileSync(stderrPath, "utf8") : "";
    if (!exitDoc) {
      return {
        status: null,
        signal: "SIGTERM",
        stdout,
        stderr,
        error: Object.assign(new Error(`Aqua QA runner timed out after ${timeoutMs}ms`), { code: "ETIMEDOUT" }),
      };
    }
    return {
      status: exitDoc.status ?? (exitDoc.error ? 1 : 0),
      signal: exitDoc.signal ?? null,
      stdout,
      stderr,
      ...(exitDoc.error ? { error: new Error(exitDoc.error) } : {}),
    };
  } finally {
    if (bootstrapped) {
      try { run("/bin/launchctl", ["bootout", `gui/${uid}/${label}`], CAPTURE); } catch { /* already exited */ }
    }
    try { io.rmSync(workDir, { recursive: true, force: true }); } catch { /* best-effort cleanup */ }
  }
}

const invokedAsRunner = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();

if (invokedAsRunner && process.argv[2] === "--exec" && process.argv[3]) {
  const spec = JSON.parse(fs.readFileSync(process.argv[3], "utf8"));
  const r = backgroundSpawnSync(spec.command, spec.args ?? [], {
    cwd: spec.cwd ?? process.cwd(),
    env: spec.env ?? process.env,
    encoding: "utf8",
    stdio: ["ignore", "inherit", "inherit"],
    shell: false,
    windowsHide: true,
    maxBuffer: 64 * 1024 * 1024,
  });
  const tmp = `${spec.exitFile}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify({
    status: r.status ?? (r.error ? 1 : 0),
    signal: r.signal ?? null,
    error: r.error ? String(r.error.message ?? r.error) : null,
  }), { mode: 0o600 });
  fs.renameSync(tmp, spec.exitFile);
  process.exit(0);
}

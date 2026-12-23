import { execFile, spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

const WINDOWS = process.platform === "win32";

const FRONT_WINDOWS = `Add-Type -Namespace Q -Name F -MemberDefinition '[DllImport("user32.dll")] public static extern System.IntPtr GetForegroundWindow(); [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint p);'
while ($true) { $p = [uint32]0; [void][Q.F]::GetWindowThreadProcessId([Q.F]::GetForegroundWindow(), [ref]$p); [Console]::Out.WriteLine($p); Start-Sleep -Milliseconds 100 }`;
const FRONT_MAC = `while :; do lsappinfo info -only pid "$(lsappinfo front)" | sed 's/[^0-9]//g'; sleep 0.1; done`;

function run(program, args, { input, env, timeout = 180_000 } = {}) {
  return new Promise((resolve) => {
    const child = execFile(program, args, { env, timeout, windowsHide: true, maxBuffer: 256 * 1024 * 1024 }, (error, stdout, stderr) =>
      resolve({ code: error ? (error.code ?? -1) : 0, stdout, stderr }));
    child.stdin.on("error", () => {});
    child.stdin.end(input ?? "");
  });
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

async function family(pid) {
  const listed = WINDOWS
    ? await run("powershell", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId)\" }"])
    : await run("ps", ["-axo", "pid=,ppid="]);
  const pairs = listed.stdout.split(/\r?\n/).map((line) => line.trim().split(/\s+/).map(Number));
  const owned = new Set([pid]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const [child, parent] of pairs)
      if (owned.has(parent) && !owned.has(child)) {
        owned.add(child);
        grew = true;
      }
  }
  return owned;
}

export class Session {
  constructor({ ctl, exe, engine }, folder, { app, engineEnv, rootPrefix }) {
    this.app = app;
    this.ctl = ctl;
    this.exe = exe;
    this.folder = folder;
    if (!engine) throw new Error("a QA session needs the installed engine");
    this.root = WINDOWS ? join(folder, "door") : mkdtempSync(rootPrefix);
    mkdirSync(this.root, { recursive: true });
    this.env = { ...process.env, RIGHTKIT_SUITE_ROOT: this.root, [engineEnv]: engine };
  }

  async call(args, input) {
    const { code, stdout, stderr } = await run(this.ctl, args, { env: this.env, input });
    if (code !== 0) throw new Error(`${args.slice(0, 2).join(" ")}: ${(stderr || stdout).trim() || `exit ${code}`}`);
    return JSON.parse(stdout);
  }

  watchFront() {
    this.front = [];
    this.watcher = WINDOWS
      ? spawn("powershell", ["-NoProfile", "-Command", FRONT_WINDOWS], { windowsHide: true, stdio: ["ignore", "pipe", "ignore"] })
      : spawn("/bin/sh", ["-c", FRONT_MAC], { stdio: ["ignore", "pipe", "ignore"] });
    createInterface({ input: this.watcher.stdout }).on("line", (line) => this.front.push(Number(line.trim())));
  }

  async open(hidden) {
    this.watchFront();
    this.recorded = true;
    const opened = await this.call(["qa", "open", "--app", this.app,"--exe", this.exe, ...(hidden ? [] : ["--visible"])]);
    this.pid = opened.pid;
    this.hidden = hidden;
    return { pid: opened.pid, door: "owner", mode: hidden ? "hidden" : "visible", focus: false, health: { ok: true, ...opened.health } };
  }

  async order(method, params) {
    const [answer] = await this.call(["qa", "do", "--app", this.app], JSON.stringify([{ method, params }]));
    if (!answer.ok) throw new Error(`${method}: ${answer.error?.message ?? JSON.stringify(answer.error)}`);
    const { result } = answer;
    if (result?.code !== "user_active" && result?.ok === false) throw new Error(`${method}: ${JSON.stringify(result.error ?? result)}`);
    return result;
  }

  async close() {
    const owned = this.pid ? await family(this.pid) : new Set();
    this.keepLog(this.root);
    let failure;
    try {
      await this.call(["qa", "close", "--app", this.app]);
    } catch (error) {
      failure = error;
    }
    this.recorded = false;
    this.watcher?.kill();
    const samples = this.front ?? [];
    const readable = samples.filter((pid) => pid > 0);
    const inFront = [...new Set(readable.filter((pid) => owned.has(pid)))];
    const live = await this.call(["--list"]);
    const proof = {
      pid: this.pid,
      process_gone: this.pid === undefined || !alive(this.pid),
      endpoint_closed: !live.some((record) => record.service.startsWith(`control-${this.app}`)),
      front_samples: samples.length,
      frontmost_pid_unavailable_samples: samples.length - readable.length,
      frontmost_unchanged: readable.length > 0 && new Set(readable).size === 1,
      owned_never_frontmost: readable.length > 0 && inFront.length === 0,
      owned_frontmost_pids: inFront,
    };
    rmSync(this.root, { recursive: true, force: true });
    if (failure) throw failure;
    return proof;
  }

  keepLog(folder) {
    for (const item of readdirSync(folder, { withFileTypes: true })) {
      const path = join(folder, item.name);
      if (item.isDirectory()) this.keepLog(path);
      else if (item.name === "app.log" && existsSync(path)) cpSync(path, join(this.folder, "app.log"));
    }
  }

  async shot(name, target, window, mask) {
    const reply = await this.order("screenshot", { inline: true, ...(target && { target }), ...(window && { window }), ...(mask?.length && { mask }) });
    if (typeof reply.masked !== "number") throw new Error("the app does not redact screenshots; capture refused");
    const png = Buffer.from(reply.data, "base64");
    if (png.subarray(1, 4).toString() !== "PNG") throw new Error("the screenshot is not a PNG");
    const path = join(this.folder, `${name}.png`);
    writeFileSync(path, png);
    return { path, size: { width: png.readUInt32BE(16), height: png.readUInt32BE(20) }, target };
  }
}

import fs from "node:fs";
import { spawnSync } from "./background-process.mjs";

const systemTool = (name, candidates) => candidates.find((c) => { try { return fs.statSync(c).isFile(); } catch { return false; } }) ?? name;
const PS = () => systemTool("ps", ["/bin/ps", "/usr/bin/ps"]);
const SYSCTL = () => systemTool("sysctl", ["/usr/sbin/sysctl", "/sbin/sysctl"]);
const run = (spawn, command, args, env = {}) => spawn(command, args, { encoding: "utf8", env: { ...process.env, ...env }, timeout: 30_000, maxBuffer: 1 << 20 });

export function lockBootTimeMs({ platform = process.platform, readFile = fs.readFileSync, spawn = spawnSync } = {}) {
  if (platform === "linux") {
    const m = /^btime (\d+)$/m.exec(String(readFile("/proc/stat", "utf8")));
    if (!m) throw new Error("no btime in /proc/stat");
    return Number(m[1]) * 1000;
  }
  if (platform === "darwin") {
    const r = run(spawn, SYSCTL(), ["-n", "kern.boottime"]);
    const m = /sec = (\d+)/.exec(String(r.stdout ?? ""));
    if (r.error || r.status !== 0 || !m) throw new Error("cannot read kern.boottime");
    return Number(m[1]) * 1000;
  }
  if (platform === "win32") {
    const script = "'BOOT:' + ([DateTimeOffset](Get-CimInstance Win32_OperatingSystem).LastBootUpTime).ToUnixTimeMilliseconds()";
    const r = run(spawn, "powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")]);
    const m = /BOOT:(\d+)/.exec(String(r.stdout ?? ""));
    if (r.error || r.status !== 0 || !m) throw new Error("cannot read the boot time");
    return Number(m[1]);
  }
  throw new Error(`no boot time on ${platform}`);
}

export function lockProcessIdentity(pid, { platform = process.platform, spawn = spawnSync, kill = process.kill.bind(process) } = {}) {
  if (pid === process.pid && platform === "win32") return { alive: true, startedMs: Math.round(performance.timeOrigin) };
  let exists = true;
  try { kill(pid, 0); } catch (e) { if (e.code === "ESRCH") exists = false; else if (e.code !== "EPERM") throw e; }
  if (!exists) return { alive: false, startedMs: null };
  if (platform === "win32") {
    const script = `$p = Get-Process -Id ${Number(pid)} -ErrorAction SilentlyContinue; if ($p) { 'START:' + ([DateTimeOffset]$p.StartTime).ToUnixTimeMilliseconds() } else { 'GONE' }`;
    const r = run(spawn, "powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")]);
    if (r.error || r.status !== 0) throw new Error(`powershell: ${r.error?.message ?? `exit ${r.status}`}`);
    const out = String(r.stdout ?? "").trim();
    if (out === "GONE") return { alive: false, startedMs: null };
    const m = /START:(\d+)/.exec(out);
    if (!m) throw new Error(`cannot read the start time of pid ${pid}`);
    return { alive: true, startedMs: Number(m[1]) };
  }
  const r = run(spawn, PS(), ["-o", "lstart=", "-p", String(pid)], { LC_ALL: "C", LANG: "C" });
  if (r.error) throw new Error(`ps: ${r.error.message}`);
  const text = String(r.stdout ?? "").trim();
  if (text === "") { if (r.status === 1) return { alive: false, startedMs: null }; throw new Error(`ps gave no start time for pid ${pid}`); }
  const startedMs = Date.parse(text.replace(/\s+/g, " "));
  if (!Number.isFinite(startedMs)) throw new Error(`cannot read the start time of pid ${pid} (${text})`);
  return { alive: true, startedMs };
}

import { spawnSync } from "./background-process.mjs";

export function parseCpuSeconds(text) {
  if (typeof text !== "string") return null;
  let total = null;
  for (const line of text.split("\n")) {
    const value = line.trim();
    if (!value) continue;
    const match = value.match(/^(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+(?:\.\d+)?)$/);
    if (!match) continue;
    const [, days, hours, minutes, seconds] = match;
    total = (total ?? 0)
      + Number(days ?? 0) * 86_400
      + Number(hours ?? 0) * 3_600
      + Number(minutes) * 60
      + Number(seconds);
  }
  return total;
}

// Windows has no process group: the CPU of a step is that of the process and of everything it started that still runs.
const windowsTreeCpu = (pid) => `$all = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,KernelModeTime,UserModeTime
$ids = [System.Collections.Generic.HashSet[uint32]]::new(); [void]$ids.Add([uint32]${Number(pid)})
do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains($p.ParentProcessId)) { [void]$ids.Add($p.ProcessId) } } } while ($ids.Count -gt $n)
$t = [uint64]0; foreach ($p in $all) { if ($ids.Contains($p.ProcessId)) { $t += $p.KernelModeTime + $p.UserModeTime } }
[string]($t / 10000000)`;

/** The folders a compile writes to: Cargo's outputs, its separate build folder (the machine's one), and the app's own cache. */
export function progressFolders(env, { target = null, appCache = null } = {}) {
  return [...new Set([target ?? env.CARGO_TARGET_DIR, env.CARGO_BUILD_TARGET_DIR, env.CARGO_BUILD_BUILD_DIR, appCache].filter(Boolean))];
}

export function processGroupCpuSeconds(pid, { platform = process.platform, run = spawnSync } = {}) {
  if (!pid) return null;
  if (platform === "win32") {
    const probe = run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", windowsTreeCpu(pid)], { encoding: "utf8", windowsHide: true, timeout: 20_000 });
    const seconds = Number(String(probe?.stdout ?? "").trim().replace(",", "."));
    return probe?.status === 0 && String(probe.stdout ?? "").trim() && Number.isFinite(seconds) ? seconds : null;
  }
  const probe = run("ps", ["-o", "cputime=", "-g", String(pid)], { encoding: "utf8" });
  if (!probe || probe.status !== 0) return null;
  return parseCpuSeconds(probe.stdout ?? "");
}

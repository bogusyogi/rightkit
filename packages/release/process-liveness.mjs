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

export function processGroupCpuSeconds(pid, { platform = process.platform, run = spawnSync } = {}) {
  if (!pid || platform === "win32") return null;
  const probe = run("ps", ["-o", "cputime=", "-g", String(pid)], { encoding: "utf8" });
  if (!probe || probe.status !== 0) return null;
  return parseCpuSeconds(probe.stdout ?? "");
}

"""External desktop process measurements. Never launch, stop or inject into a product."""
import argparse

import ctypes as c
import datetime
import json
import math
from pathlib import Path
import statistics
import subprocess
import sys
import time

MIB = 1024 ** 2


def config(path):
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if data.get("schema") != 1 or not data.get("roles") or "shell" not in data["roles"]:
        raise ValueError("expected schema 1 and shell role")
    names = set()
    for role, binaries in data["roles"].items():
        if not role or not isinstance(binaries, list) or not binaries:
            raise ValueError("empty process role")
        for name in binaries:
            if not isinstance(name, str) or not name or Path(name).name != name or name.lower() in names:
                raise ValueError("expected unique executable basenames")
            names.add(name.lower())
    for role in [*data["roles"], "webview"]:
        for key in ("growth_mib", "growth_mib_min", "idle_cpu_pct", "handles", "threads"):
            n = data["limits"][role][key]
            if type(n) not in (int, float) or not math.isfinite(n) or n <= 0:
                raise ValueError(f"invalid {role}.{key}")
    if not data.get("phases"):
        raise ValueError("missing phases")
    for phase, required in data["phases"].items():
        if not phase or not isinstance(required, list) or "shell" not in required or set(required) - {*data["roles"], "webview"}:
            raise ValueError("invalid required roles")
    return data


def windows():
    import psutil
    user = c.WinDLL("user32")
    kernel = c.WinDLL("kernel32")
    kernel.OpenProcess.restype = c.c_void_p
    procs = {}
    for p in psutil.process_iter(["pid", "name", "ppid"]):
        name = (p.info["name"] or "").lower().removesuffix(".exe")
        procs[p.pid] = (name, p.info["ppid"], p)
    return procs, user, kernel


def win_metrics(pid, p, user, kernel):
    with p.oneshot():
        m = p.memory_info()
        cpu = p.cpu_times()
        row = dict(start=p.create_time(), cpu=cpu.user + cpu.system,
                   memory=m.private, rss=m.rss, handles=p.num_handles(),
                   threads=p.num_threads(), writes=p.io_counters().write_bytes)
        h = kernel.OpenProcess(0x400, False, pid)
        if not h:
            raise OSError("cannot query GUI resources")
        try:
            for n, key in enumerate(("gdi", "user")):
                row[key] = user.GetGuiResources(c.c_void_p(h), n)
        finally:
            kernel.CloseHandle(c.c_void_p(h))
        row["thread_cpu"] = {str(t.id): t.user_time + t.system_time for t in p.threads()}
        return row


def mac():
    lib = c.CDLL(None)
    table = subprocess.check_output(["ps", "-axo", "pid=,ppid=,comm="], text=True)
    procs = {}
    for line in table.splitlines():
        parts = line.split(None, 2)
        if len(parts) == 3:
            pid, parent, path = parts
            procs[int(pid)] = (Path(path).name.lower(), int(parent), None)
    return procs, lib, None


def mac_metrics(pid, _, lib, unused):
    # Darwin rusage_info_v2: UUID, then uint64 fields (sys/resource.h).
    r = (c.c_uint64 * 32)()
    if lib.proc_pid_rusage(pid, 2, c.byref(r)) != 0:
        raise OSError("proc_pid_rusage")
    task = (c.c_uint32 * 24)()
    if lib.proc_pidinfo(pid, 4, 0, c.byref(task), c.sizeof(task)) < 96:
        raise OSError("PROC_PIDTASKINFO")
    fds = lib.proc_pidinfo(pid, 1, 0, None, 0)
    if fds <= 0:
        raise OSError("PROC_PIDLISTFDS")
    buf = c.create_string_buffer(fds + 1024)
    size = lib.proc_pidinfo(pid, 1, 0, buf, len(buf))
    if size <= 0 or size == len(buf):
        raise OSError("incomplete descriptor list")
    # rusage CPU counters are Mach absolute-time ticks on Apple Silicon.
    scale = (c.c_uint32 * 2)()
    if lib.mach_timebase_info(c.byref(scale)) or not scale[1]:
        raise OSError("mach_timebase_info")
    return dict(start=r[10], cpu=(r[2] + r[3]) * scale[0] / scale[1] / 1e9, memory=r[9], rss=r[8],
                writes=r[19], handles=size // 8, threads=task[21])


def sample(policy):
    win = sys.platform == "win32"
    if not win and sys.platform != "darwin":
        raise RuntimeError("expected Windows or macOS")
    table, api, extra = windows() if win else mac()
    roles = {n.lower(): role for role, names in policy["roles"].items() for n in names}
    owners = {pid for pid, (n, _, _) in table.items() if roles.get(n) == "shell"}
    rows = []
    for pid, (name, parent, proc) in table.items():
        role = roles.get(name)
        if not role and (name == "msedgewebview2" or name.startswith("com.apple.webkit.")):
            seen = set()
            ancestor = parent
            while ancestor in table and ancestor not in owners and ancestor not in seen:
                seen.add(ancestor)
                ancestor = table[ancestor][1]
            if ancestor in owners or (not win and hasattr(api, "responsibility_get_pid_responsible_for_pid")
                                      and api.responsibility_get_pid_responsible_for_pid(pid) in owners):
                role = "webview"
        if role:
            try:
                data = (win_metrics if win else mac_metrics)(pid, proc, api, extra)
            except Exception as exc:
                data = {"error": type(exc).__name__}
            rows.append(dict(role=role, pid=pid, name=name, **data))
    return rows


def verdict(samples, policy, required, idle):
    issues, blocked, stats = [], [], {}
    if len(samples) < 3:
        blocked.append("insufficient samples")
    roles = set(required) | {r["role"] for _, rows in samples for r in rows}
    for role in sorted(roles):
        series = [[r for r in rows if r["role"] == role] for _, rows in samples]
        if not series or any(not group or any("error" in r for r in group) for group in series):
            blocked.append(role + ": missing or unreadable samples")
            continue
        ids = [{(r["pid"], r["start"]) for r in group} for group in series]
        if any(i != ids[0] for i in ids):
            blocked.append(role + ": process set changed")
            continue
        duration = samples[-1][0] - samples[0][0]
        if duration <= 0:
            blocked.append("invalid duration")
            continue
        def values(key):
            return [sum(row[key] for row in group) for group in series]
        mem = values("memory")
        delta = (mem[-1] - mem[0]) / MIB
        cpu = values("cpu")
        cpu_pct = 100 * (cpu[-1] - cpu[0]) / duration
        limits = policy["limits"][role]
        info = stats[role] = dict(start_mib=mem[0]/MIB, peak_mib=max(mem)/MIB,
                                  growth_mib=delta, cpu_pct=cpu_pct,
                                  rss_peak_mib=max(values("rss"))/MIB,
                                  writes_mib=(values("writes")[-1]-values("writes")[0])/MIB)
        if "thread_cpu" in series[0][0]:
            def counters(group):
                return {(r["pid"], tid): value for r in group for tid, value in r["thread_cpu"].items()}
            first, last = counters(series[0]), counters(series[-1])
            common = first.keys() & last.keys()
            if common:
                hottest = max(common, key=lambda k: last[k] - first[k])
                info["hot_thread"] = dict(pid=hottest[0], tid=hottest[1],
                                          cpu_pct=100 * (last[hottest] - first[hottest]) / duration)
        if idle and cpu_pct > limits["idle_cpu_pct"]:
            issues.append(role + ": idle CPU")
        # Compare settled windows rather than a transient allocation high-water mark.
        width = max(1, len(mem)//4)
        growth = (statistics.median(mem[-width:])-statistics.median(mem[:width])) / MIB
        elapsed = statistics.mean(t for t, _ in samples[-width:])-statistics.mean(t for t, _ in samples[:width])
        if elapsed > 0 and len(mem) >= 3:
            info["growth_mib_min"] = 60 * growth/elapsed
            if growth > limits["growth_mib"] and info["growth_mib_min"] > limits["growth_mib_min"]:
                # Separate a single load followed by a plateau from ongoing growth.
                middle = statistics.median(mem[width:-width])
                if min(middle - statistics.median(mem[:width]),
                       statistics.median(mem[-width:]) - middle) > growth * MIB * .1:
                    issues.append(role + ": sustained memory growth")
                else:
                    blocked.append(role + ": step change, repeat after warm-up")
        for key in ("handles", "threads", "gdi", "user"):
            if key in series[0][0]:
                seq = values(key)
                info[key + "_delta"] = seq[-1] - seq[0]
                if info[key + "_delta"] > limits.get(key, limits["handles"]):
                    issues.append(role + ": " + key)
    return dict(status="fail" if issues else "blocked" if blocked else "pass",
                failures=issues, blocked=blocked, metrics=stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("policy")
    parser.add_argument("output", type=Path)
    parser.add_argument("--phase", default="idle")
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--interval", type=float, default=5)
    args = parser.parse_args()
    policy = config(args.policy)
    required = policy["phases"][args.phase]
    if not 0 < args.interval <= args.seconds / 2:
        parser.error("need at least three samples")
    args.output.mkdir(parents=True, exist_ok=False)
    start = time.monotonic()
    samples = []
    with (args.output/"samples.jsonl").open("x") as out:
        while True:
            t = time.monotonic() - start
            rows = sample(policy)
            samples.append((t, rows))
            print(json.dumps(dict(t=t, utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                                  processes=rows)), file=out, flush=True)
            if t >= args.seconds:
                break
            time.sleep(min(args.interval, args.seconds-t))
    result = verdict(samples, policy, required, args.phase in ("idle", "parked"))
    # The observer can establish resource limits, never that the app performed an action.
    result["scope"] = "process budgets only"
    result["journey_verified"] = False
    result.update(platform=sys.platform, phase=args.phase, elapsed=t, samples=len(samples))
    (args.output/"result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))
    raise SystemExit({"pass":0,"fail":1,"blocked":2}[result["status"]])


if __name__ == "__main__":
    main()

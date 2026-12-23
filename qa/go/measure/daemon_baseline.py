#!/usr/bin/env python3
"""Measure and render the S0/S1/S10/S50 daemon resource baseline.

Drives a real running daemon through the four plan scenarios and captures
`GET /runtime/resource-metrics` at each point, then renders the Markdown table
`docs/pending/performance.md` specifies. No estimates: every cell is a value observed
from the current daemon.

Scenarios:
  S0  -- idle daemon, zero sessions
  S1  -- one root session
  S10 -- ten root sessions
  S50 -- fifty root sessions

Invariants (P2-1):
  - S0 refuses contamination: pre-existing sessions outside this harness cause
    a hard error. Deletion is only ever permitted against a dedicated QA daemon
    this harness spawned itself (--isolate: fresh OS-assigned port, scratch
    database under a temp dir, isolated RIGHTKIT_SUITE_ROOT, torn down at exit);
    an externally discovered daemon is never deleted from beyond sessions the
    harness created. S0 never silently includes unrelated sessions.
  - S1/S10/S50 labels match actual live/concurrent count verified via
    `liveSessions` after creation.
  - Latency and round-trips are delta-scoped per scenario (snapshot before ->
    scenario-local traffic -> snapshot after), not copied process-global
    totals. Raw rows are emitted alongside aggregation.
  - Output includes schema, timestamp, host, source SHA, daemon profile,
    scenario definition, raw metric payload, aggregation, and observed session
    count.
  - LSP bridge count comes from real workspace-manager state
    (the LSP workspace manager's bridge count), surfaced
    as `lspBridges.count` with `available=true` (stable shape `available`,
    `count`, `note` preserved).

Counters are bounded (`MAX_LATENCY_SAMPLES=1024`, `MAX_DISTINCT_ROWS=512`);
excess evicts oldest-first or increments `droppedRows`. Reset/snapshot
semantics are explicit: harness uses before/after snapshots and attributes
the delta to each scenario; it never invents numbers.

Product names come from the --product JSON file the consumer keeps:
name, schemaPrefix, urlVariable, tokenVariable, portFile (under the home
directory), binary, serveBinaryVariable, binaryCandidates (under --repo),
buildHint, configDir (under the isolated suite root), configSourceVariable,
suiteRootVariable.

Daemon connection: honours urlVariable + tokenVariable, else reads ~/portFile
(the `StartupInfo` JSON line). With --isolate both are ignored: the harness
launches `<binary> serve --port 0 --db <scratch>/baseline.db` itself, positively
verifies the reported DatabasePath against its scratch path, and records the
isolation method in provenance.
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import platform
import queue
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path

SCENARIOS = [("S0", 0), ("S1", 1), ("S10", 10), ("S50", 50)]
STARTUP_LINE_TIMEOUT_S = 120.0
READY_TIMEOUT_S = 120.0
PRODUCT: dict = {}
REPO = Path(".")


def resolve_daemon() -> tuple[str, str]:
    url = os.environ.get(PRODUCT["urlVariable"])
    token = os.environ.get(PRODUCT["tokenVariable"])
    if url and token:
        return url.rstrip("/"), token
    port_file = Path.home() / PRODUCT["portFile"]
    if port_file.exists():
        info = json.loads(port_file.read_text())
        return f"http://127.0.0.1:{info['Port']}", info["Token"]
    raise SystemExit(
        f"No daemon connection found. Start one with `{PRODUCT['binary']} serve` and set "
        f"{PRODUCT['urlVariable']}/{PRODUCT['tokenVariable']}, or leave ~/{PRODUCT['portFile']}. "
        "For a fully isolated run use --isolate instead."
    )


@dataclass
class IsolatedDaemon:

    proc: subprocess.Popen
    base: str
    token: str
    pid: int
    port: int
    binary: str
    scratch_dir: Path
    db_path: Path
    home_dir: Path
    stderr_log: object

    def shutdown(self) -> None:
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                try:
                    self.proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    pass
        for stream in (self.proc.stdout, self.stderr_log):
            try:
                if stream is not None:
                    stream.close()
            except Exception:
                pass
        shutil.rmtree(self.scratch_dir, ignore_errors=True)


def resolve_serve_binary() -> Path:
    override = os.environ.get(PRODUCT["serveBinaryVariable"])
    candidates = [Path(override)] if override else []
    candidates.extend(REPO / candidate for candidate in PRODUCT["binaryCandidates"])
    for candidate in candidates:
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise SystemExit(
        f"--isolate needs a built engine binary; {PRODUCT['buildHint']} or point "
        f"{PRODUCT['serveBinaryVariable']} at one. Checked: {[str(c) for c in candidates]}"
    )


def _pump_stdout(pipe, sink: queue.Queue) -> None:
    try:
        for line in pipe:
            sink.put(line)
    finally:
        sink.put(None)


def _await_startup_info(proc: subprocess.Popen, timeout_s: float) -> tuple[dict | None, str | None]:
    lines: queue.Queue = queue.Queue()
    threading.Thread(target=_pump_stdout, args=(proc.stdout, lines), daemon=True).start()
    deadline = time.monotonic() + timeout_s
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return None, f"timed out after {timeout_s:.0f}s waiting for the StartupInfo line"
        try:
            line = lines.get(timeout=min(remaining, 0.5))
        except queue.Empty:
            if proc.poll() is not None:
                return None, "daemon exited before emitting the StartupInfo line"
            continue
        if line is None:
            return None, "daemon exited before emitting the StartupInfo line"
        text = line.strip()
        if not text.startswith("{"):
            continue
        try:
            candidate = json.loads(text)
        except json.JSONDecodeError:
            continue
        if isinstance(candidate, dict) and "Port" in candidate and "Token" in candidate:
            return candidate, None


def _probe_ready(base: str, token: str) -> bool:
    req = urllib.request.Request(
        f"{base}/runtime/resource-metrics",
        headers={"Authorization": f"Bearer {token}"},
    )
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            return resp.status == 200
    except Exception:
        return False


def _wait_until_ready(base: str, token: str, timeout_s: float) -> None:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if _probe_ready(base, token):
            return
        time.sleep(0.25)
    raise SystemExit(f"--isolate: daemon never became ready within {timeout_s:.0f}s at {base}")


def spawn_isolated_daemon() -> IsolatedDaemon:
    binary = resolve_serve_binary()
    scratch_dir = Path(tempfile.mkdtemp(prefix=f"{PRODUCT['schemaPrefix']}-baseline-"))
    db_path = scratch_dir / "baseline.db"
    home_dir = scratch_dir / "home"
    home_dir.mkdir()
    stderr_log = open(scratch_dir / "serve.stderr.log", "wb")
    env = dict(os.environ)
    env[PRODUCT["suiteRootVariable"]] = str(home_dir)

    config_copied = False
    config_src = os.environ.get(PRODUCT["configSourceVariable"])
    if config_src:
        src = Path(config_src)
        if src.is_file():
            cfg_dir = home_dir / PRODUCT["configDir"]
            cfg_dir.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, cfg_dir / "config.toml")
            config_copied = True

    def fail(reason: str) -> SystemExit:
        detail = ""
        try:
            stderr_log.flush()
            detail = (scratch_dir / "serve.stderr.log").read_text(errors="replace")[-2000:]
        except Exception:
            pass
        if proc is not None and proc.poll() is None:
            proc.kill()
        try:
            stderr_log.close()
        except Exception:
            pass
        shutil.rmtree(scratch_dir, ignore_errors=True)
        return SystemExit(f"--isolate: {reason}\n[serve stderr tail]\n{detail}")

    proc = None
    try:
        proc = subprocess.Popen(
            [str(binary), "serve", "--port", "0", "--db", str(db_path)],
            stdout=subprocess.PIPE,
            stderr=stderr_log,
            env=env,
            text=True,
        )
    except OSError as error:
        raise fail(f"failed to launch {binary}: {error}") from error

    info, problem = _await_startup_info(proc, STARTUP_LINE_TIMEOUT_S)
    if info is None:
        raise fail(problem or "no StartupInfo line")

    reported_db = Path(str(info.get("DatabasePath", "")))
    if reported_db.resolve() != db_path.resolve():
        raise fail(
            f"daemon reported DatabasePath={info.get('DatabasePath')!r} but expected "
            f"{str(db_path)!r}; refusing to treat it as the isolated instance"
        )

    port = int(info["Port"])
    daemon = IsolatedDaemon(
        proc=proc,
        base=f"http://127.0.0.1:{port}",
        token=str(info["Token"]),
        pid=proc.pid,
        port=port,
        binary=str(binary),
        scratch_dir=scratch_dir,
        db_path=db_path,
        home_dir=home_dir,
        stderr_log=stderr_log,
    )
    _wait_until_ready(daemon.base, daemon.token, READY_TIMEOUT_S)
    if config_copied:
        print(f"[isolate] copied provider config from {PRODUCT['configSourceVariable']} into scratch home.")
    return daemon


def request(base: str, token: str, method: str, path: str, body: dict | None = None) -> dict | list:
    req = urllib.request.Request(
        f"{base}{path}",
        data=json.dumps(body).encode() if body is not None else None,
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
        },
        method=method,
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            raw = resp.read().decode()
            if not raw:
                return {}
            return json.loads(raw)
    except urllib.error.HTTPError as error:
        raise SystemExit(f"daemon {method} {path} -> HTTP {error.code}: {error.read().decode()}") from error


def list_sessions(base: str, token: str) -> list:
    result = request(base, token, "GET", "/sessions")
    if isinstance(result, list):
        return result
    if isinstance(result, dict) and isinstance(result.get("sessions"), list):
        return result["sessions"]
    return []


def get_source_sha() -> str:
    for cmd in (["git", "rev-parse", "HEAD"], ["git", "rev-parse", "--short", "HEAD"]):
        try:
            out = subprocess.check_output(cmd, stderr=subprocess.DEVNULL, timeout=5)
            sha = out.decode().strip()
            if sha:
                return sha
        except Exception:
            continue
    return "unknown"


def get_host() -> str:
    try:
        return socket.gethostname()
    except Exception:
        return platform.node() or "unknown"


def create_sessions(base: str, token: str, count: int) -> list[str]:
    ids: list[str] = []
    for i in range(count):
        body = {
            "title": f"baseline-{i}",
            "workspaceRoot": "/tmp",
            "permissionMode": "ask",
        }
        response = request(base, token, "POST", "/sessions", body)
        assert isinstance(response, dict)
        session_id = response.get("id") or response.get("sessionId")
        if not session_id:
            raise SystemExit(f"create session {i}: response had no id: {response}")
        ids.append(session_id)
    return ids


def fetch_metrics(base: str, token: str) -> dict:
    result = request(base, token, "GET", "/runtime/resource-metrics")
    assert isinstance(result, dict)
    return result


def compute_delta(before: dict, after: dict) -> dict:
    before_lat = before.get("turnLatency", {})
    after_lat = after.get("turnLatency", {})
    before_rt = before.get("roundTripsPerTask", {})
    after_rt = after.get("roundTripsPerTask", {})

    before_samples = int(before_lat.get("samples") or 0)
    after_samples = int(after_lat.get("samples") or 0)
    before_total = int(before_rt.get("total") or 0)
    after_total = int(after_rt.get("total") or 0)

    before_raw = before_lat.get("rawSamples") or []
    after_raw = after_lat.get("rawSamples") or []
    delta_samples = max(0, after_samples - before_samples)
    delta_truncated = delta_samples > len(after_raw)
    if delta_samples and not delta_truncated:
        delta_raw = after_raw[-delta_samples:]
    else:
        delta_raw = []

    before_rows = {r.get("task"): r.get("roundTrips", 0) for r in (before_rt.get("rows") or []) if r.get("task")}
    after_rows = {r.get("task"): r.get("roundTrips", 0) for r in (after_rt.get("rows") or []) if r.get("task")}
    delta_rows: list[dict] = []
    for task, count in after_rows.items():
        prev = before_rows.get(task, 0)
        delta = count - prev
        if delta > 0:
            delta_rows.append({"task": task, "roundTrips": delta})
        elif task not in before_rows and count > 0:
            delta_rows.append({"task": task, "roundTrips": count})
    delta_rows.sort(key=lambda r: r["task"])

    p50 = p95 = None
    if delta_raw:
        sorted_raw = sorted(delta_raw)
        p50 = _nearest_rank(sorted_raw, 50)
        p95 = _nearest_rank(sorted_raw, 95)
    elif delta_samples == 0:
        p50 = None
        p95 = None

    return {
        "latency": {
            "samplesDelta": delta_samples,
            "p50MsDelta": p50,
            "p95MsDelta": p95,
            "rawSamplesDelta": delta_raw,
            "rawSamplesTruncated": delta_truncated,
            "beforeSamples": before_samples,
            "afterSamples": after_samples,
            "afterP50Ms": after_lat.get("p50Ms"),
            "afterP95Ms": after_lat.get("p95Ms"),
        },
        "roundTrips": {
            "totalDelta": max(0, after_total - before_total),
            "rowsDelta": delta_rows,
            "beforeTotal": before_total,
            "afterTotal": after_total,
            "droppedRowsAfter": after_rt.get("droppedRows", 0),
        },
    }


def _nearest_rank(sorted_vals: list[int], percent: int) -> int:
    n = len(sorted_vals)
    if n == 0:
        raise ValueError("empty")
    rank = (percent * n + 99) // 100
    idx = max(0, min(rank - 1, n - 1))
    return sorted_vals[idx]


def render_markdown(scenarios: list[dict]) -> str:
    def fmt(value):
        return "not measured" if value is None else str(value)

    lines = [
        "| Scenario | RSS | wakeups/s | open SSE streams | LSP bridges | liveSessions (observed) | turn p50 (delta) | turn p95 (delta) | round-trips (delta) |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    for entry in scenarios:
        agg = entry["aggregation"]
        raw = entry["rawMetricPayload"]
        daemon = raw.get("daemon", {})
        wakeups = daemon.get("wakeups", {})
        lat_delta = agg["latency"]
        rt_delta = agg["roundTrips"]
        lines.append(
            "| {scenario} | {rss} | {wakeups} | {sse} | {lsp} | {observed} | {p50} | {p95} | {rt} |".format(
                scenario=entry["scenario"],
                rss=fmt(raw.get("daemon", {}).get("rssBytes")),
                wakeups=fmt(wakeups.get("perSecond")),
                sse=fmt(raw.get("openSseStreams")),
                lsp=fmt((raw.get("lspBridges") or {}).get("count")),
                observed=fmt(entry["observedSessionCount"]),
                p50=fmt(lat_delta.get("p50MsDelta")),
                p95=fmt(lat_delta.get("p95MsDelta")),
                rt=fmt(rt_delta.get("totalDelta") if rt_delta.get("totalDelta", 0) != 0 or lat_delta.get("samplesDelta", 0) != 0 else None),
            )
        )
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--render-to",
        metavar="PATH",
        help="Write the Markdown table to PATH instead of stdout.",
    )
    parser.add_argument(
        "--json-to",
        metavar="PATH",
        help="Write raw machine-readable samples + provenance JSON to PATH.",
    )
    parser.add_argument(
        "--isolate",
        action="store_true",
        help=(
            "Instead of attaching to an existing daemon, launch a dedicated throwaway "
            "measurement daemon on scratch storage (OS-assigned port, fresh temp database, "
            "isolated RIGHTKIT_SUITE_ROOT) and tear it down at exit. Deleting pre-existing sessions "
            "is only ever permitted on this harness-spawned instance; without --isolate, "
            "contamination refuses and only sessions this harness created are ever deleted."
        ),
    )
    parser.add_argument(
        "--traffic-per-session",
        type=int,
        default=0,
        metavar="N",
        help="Scenario-local synthetic traffic: send N trivial messages per scenario (requires provider; 0 = idle-only, still delta-scoped).",
    )
    parser.add_argument("--product", required=True, metavar="PATH", help="The consumer's product JSON.")
    parser.add_argument("--repo", default=".", metavar="DIR", help="The consumer's repository root.")
    args = parser.parse_args()
    global REPO
    PRODUCT.update(json.loads(Path(args.product).read_text(encoding="utf-8")))
    REPO = Path(args.repo).resolve()

    isolated: IsolatedDaemon | None = None
    try:
        if args.isolate:
            isolated = spawn_isolated_daemon()
            print(
                f"[isolate] dedicated measurement daemon pid={isolated.pid} port={isolated.port} "
                f"db={isolated.db_path} home={isolated.home_dir}"
            )
            return run_measurement(args, isolated.base, isolated.token, isolated)
        base, token = resolve_daemon()
        return run_measurement(args, base, token, None)
    finally:
        if isolated is not None:
            isolated.shutdown()
            print("[isolate] tore down the dedicated measurement daemon and its scratch storage.")


def run_measurement(args: argparse.Namespace, base: str, token: str, isolated: IsolatedDaemon | None) -> int:
    timestamp = datetime.datetime.now(datetime.timezone.utc).isoformat()
    host = get_host()
    source_sha = get_source_sha()

    initial_metrics = fetch_metrics(base, token)
    initial_sessions = list_sessions(base, token)
    initial_live = int(initial_metrics.get("liveSessions") or 0)
    pre_existing = len(initial_sessions)
    isolated_ids: list[str] = []
    provenance_isolation: dict

    if initial_live != 0 or pre_existing != 0:
        if isolated is None:
            raise SystemExit(
                f"refusing contaminated S0: daemon reports liveSessions={initial_live} and "
                f"GET /sessions returned {pre_existing} session(s). This harness never deletes "
                "sessions on an externally discovered daemon. Stop other clients and clean up, or "
                "re-run with --isolate to have this harness launch a dedicated throwaway "
                "measurement daemon (fresh port + scratch database) where cleanup is safe. "
                f"Pre-existing ids: {[s.get('id') or s.get('sessionId') for s in initial_sessions[:5]]}"
            )
        for sess in initial_sessions:
            sid = sess.get("id") or sess.get("sessionId")
            if not sid:
                continue
            try:
                request(base, token, "DELETE", f"/sessions/{sid}")
                isolated_ids.append(sid)
            except SystemExit:
                pass
        time.sleep(0.3)
        verify_metrics = fetch_metrics(base, token)
        verify_sessions = list_sessions(base, token)
        if int(verify_metrics.get("liveSessions") or 0) != 0 or len(verify_sessions) != 0:
            raise SystemExit(
                f"isolation failed: after deleting {len(isolated_ids)} pre-existing sessions, "
                f"daemon still reports liveSessions={verify_metrics.get('liveSessions')} and "
                f"{len(verify_sessions)} session(s) remain."
            )
        provenance_isolation = {
            "method": "self-spawned-scratch-daemon",
            "preExistingLiveSessions": initial_live,
            "preExistingSessionCount": pre_existing,
            "isolatedSessionIds": isolated_ids,
            "verifiedZero": True,
        }
        print(f"[isolate] removed {len(isolated_ids)} pre-existing session(s) and verified zero live sessions before S0.")
    else:
        if isolated is not None:
            provenance_isolation = {
                "method": "self-spawned-scratch-daemon",
                "preExistingSessionCount": 0,
                "isolatedSessionIds": [],
                "verifiedZero": True,
            }
            print("[isolate] scratch instance started with zero pre-existing sessions.")
        else:
            provenance_isolation = {
                "method": "external-daemon-verify-only-no-deletion",
                "preExistingSessionCount": 0,
                "verifiedZero": True,
            }

    if isolated is not None:
        provenance_isolation.update(
            {
                "daemonPid": isolated.pid,
                "daemonPort": isolated.port,
                "serveBinary": isolated.binary,
                "databasePath": str(isolated.db_path),
                "scratchHome": str(isolated.home_dir),
                "ownershipProof": (
                    "harness spawned this serve process itself and verified the StartupInfo "
                    "DatabasePath equals the scratch database path it created"
                ),
            }
        )

    daemon_profile = fetch_metrics(base, token)

    scenarios_out: list[dict] = []
    created: list[str] = []

    def teardown():
        for sid in list(created):
            try:
                request(base, token, "DELETE", f"/sessions/{sid}")
            except SystemExit:
                pass
        created.clear()

    try:
        for scenario, count in SCENARIOS:
            teardown()
            time.sleep(0.2)

            before = fetch_metrics(base, token)
            before_live = int(before.get("liveSessions") or 0)
            if before_live != 0:
                raise SystemExit(
                    f"[{scenario}] expected 0 live sessions before scenario, got {before_live}; "
                    "harness isolation failed (another client created sessions concurrently)."
                )

            new_ids = create_sessions(base, token, count)
            created.extend(new_ids)
            time.sleep(0.4)

            after_create = fetch_metrics(base, token)
            observed = int(after_create.get("liveSessions") or 0)
            if observed != count:
                raise SystemExit(
                    f"[{scenario}] label expects {count} live sessions but daemon reports {observed}; "
                    f"created ids: {new_ids[:3]}"
                )

            traffic_attempts = 0
            traffic_errors: list[str] = []
            if args.traffic_per_session > 0 and count > 0:
                target = new_ids[0]
                for n in range(args.traffic_per_session):
                    traffic_attempts += 1
                    try:
                        request(base, token, "POST", f"/sessions/{target}/messages", {"text": f"baseline ping {scenario} {n}"})
                        time.sleep(0.6)
                    except SystemExit as e:
                        traffic_errors.append(str(e))

            after = fetch_metrics(base, token)
            observed_after = int(after.get("liveSessions") or 0)
            if observed_after != count:
                raise SystemExit(f"[{scenario}] observed session count drifted after traffic: expected {count}, got {observed_after}")

            delta = compute_delta(before, after)

            lat = after.get("turnLatency", {})
            rt = after.get("roundTripsPerTask", {})
            daemon = after.get("daemon", {})
            wake = daemon.get("wakeups", {})
            lsp = after.get("lspBridges", {})
            print(
                f"[{scenario}] expected={count} observed={observed_after} "
                f"rss={daemon.get('rssBytes')} wakeups/s={wake.get('perSecond')} "
                f"sse={after.get('openSseStreams')} lspBridges={lsp.get('count')} "
                f"p50(delta)={delta['latency']['p50MsDelta']} p95(delta)={delta['latency']['p95MsDelta']} "
                f"roundTrips(delta)={delta['roundTrips']['totalDelta']} rawSamplesDelta={len(delta['latency']['rawSamplesDelta'])}"
            )

            if lsp.get("count") is None:
                print(f"[{scenario}] WARNING: lspBridges.count is null — workspace-manager accessor not wired", file=sys.stderr)

            scenarios_out.append(
                {
                    "scenario": scenario,
                    "definition": {
                        "expectedSessions": count,
                        "workspaceRoot": "/tmp",
                        "permissionMode": "ask",
                        "trafficPerSession": args.traffic_per_session,
                        "trafficAttempts": traffic_attempts,
                        "trafficErrors": traffic_errors,
                    },
                    "observedSessionCount": observed_after,
                    "rawMetricPayload": after,
                    "aggregation": delta,
                    "beforeSnapshot": before,
                }
            )
    finally:
        teardown()

    provenance = {
        "schema": f"{PRODUCT['schemaPrefix']}.baseline.v1",
        "resourceMetricsSchema": f"{PRODUCT['schemaPrefix']}.resource-metrics.v1",
        "generatedAt": timestamp,
        "host": host,
        "platform": platform.platform(),
        "sourceSha": source_sha,
        "daemonProfile": daemon_profile,
        "daemonUrl": base,
        "isolation": provenance_isolation,
        "countersBounded": {"maxLatencySamples": 1024, "maxDistinctRows": 512},
        "resetSnapshotSemantics": "delta-scoped per scenario via before/after snapshot of bounded windows; process-global totals are never copied to scenario rows",
        "scenarios": scenarios_out,
    }

    table = render_markdown(scenarios_out)

    json_path = args.json_to
    if json_path is None and args.render_to is not None:
        json_path = str(Path(args.render_to).with_suffix(".json"))
    if json_path is not None:
        Path(json_path).write_text(json.dumps(provenance, indent=2, sort_keys=False) + "\n")
        print(f"Wrote raw provenance + samples JSON to {json_path}")
    else:
        print()
        print(table)
        print()
        print(json.dumps(provenance, indent=2))
        return 0

    if args.render_to:
        Path(args.render_to).write_text(table + "\n")
        print(f"Wrote baseline Markdown table to {args.render_to}")
        print()
        print(table)
    else:
        print()
        print(table)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

# Desktop resource checks

Use one policy per app. Run Python 3.11 with psutil on Windows or Python 3 on macOS. The sampler reads process counters. It never launches the app, opens a window or records audio.

From RightKit, run `python3 -B qa/go/measure/resources.py POLICY NEW_OUTPUT_DIR --phase idle --seconds 900 --interval 5`. Use `py -3.11` on Windows. Choose a fresh evidence directory on the external drive for each run. Exit codes are 0 for within budget, 1 for a breach and 2 for incomplete evidence or invalid CLI arguments. Inspect result.json and samples.jsonl.

## Enrollment

Start with this minimal example. Choose limits from healthy releases on the same machine. Add named sidecars as separate roles with their own limits. Use executable basenames without the Windows extension. Webviews are attributed through process ancestry or the responsible PID on macOS.

~~~json
{
  "schema": 1,
  "roles": {"shell": ["example", "example_dev"]},
  "phases": {"idle": ["shell"], "hub": ["shell", "webview"], "parked": ["shell"]},
  "limits": {
    "shell": {"growth_mib": 8, "growth_mib_min": 1, "idle_cpu_pct": 5, "handles": 25, "threads": 6},
    "webview": {"growth_mib": 32, "growth_mib_min": 1, "idle_cpu_pct": 5, "handles": 25, "threads": 6}
  }
}
~~~

Gate runs detector tests in qa-owner-go. In app preflight, require every supported phase, production and dev executable names and budgets sensitive to known incidents. Keep driver actions and assertions in the app journey.

## Measurement

1. Record OS, exact binary identity, acceleration, machine load and model state. Sample installed idle for 15 minutes. Repeat if the user opens the app.
2. Run a separate dev session for interactions. Wait for each role to appear. Drive Hub navigation and repeated open, close and recovery cycles through right-ctl. For voice apps measure recording, pill actions and recovery independently. Keep a timestamped action trace. Require actual controls and successful outcomes before crediting the journey. Never send a recording to a real destination.
3. Match warm states across cycles. Compare with an equivalent known-good run. A step after first use calls for another warm run. An idle transition alone cannot prove renderer suspension. TrySuspend applies to Windows WebView2. macOS WebKit can retain workers while hidden.
4. Review each role and the underlying PIDs. Windows memory is private commit, macOS memory is physical footprint. CPU is percent of one core. Windows writes include non-disk I/O. Windows GUI object deltas use the handles limit unless gdi and user are specified. Mac handles count open file descriptors. The native pill can share the shell process. Its allocations require phase comparison or a profiler.

Missing roles and changing process sets prevent a clean result. A resource pass covers only sampled budgets. Keep the driver verdict separate. A threshold breach warrants investigation and can reflect caches, thread pools or workload changes. Repeated growth at equivalent settled points is stronger leak evidence.

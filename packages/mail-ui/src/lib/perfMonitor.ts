// Main-thread stalls, long tasks and heap growth, written as structured events to the host's log
// sink so they can be read in a release build, where devtools are off.

/** Where the events go. `perfEvent` of this package fits. */
export type PerfSink = (level: "info" | "warn", event: string, fields?: Record<string, unknown>) => void;

const STALL_MS = 250; // event-loop lag above this = a user-visible freeze
const LONGTASK_MS = 120; // a single task blocking the UI this long is notable
const HEARTBEAT_MS = 1000; // expected interval between heartbeats
const MEM_SAMPLE_MS = 30000;
const HIDDEN_GAP_MS = 5000;
// Gaps bigger than this are nearly always machine sleep, OS suspend or WebView2 TrySuspend, not a
// blocked UI thread. They are logged as a suspend gap so they never look like a freeze.
const SUSPEND_GAP_MS = 5 * 60 * 1000;

interface PerfMemory {
  usedJSHeapSize: number;
  jsHeapSizeLimit: number;
}

let started = false;

function visibility(): DocumentVisibilityState | "unknown" {
  return typeof document === "undefined" ? "unknown" : document.visibilityState;
}

function classifyHeartbeatLag(
  lagMs: number,
  seen: DocumentVisibilityState | "unknown",
): "ignore" | "visible-stall" | "hidden-gap" | "suspend-gap" {
  if (lagMs < STALL_MS) return "ignore";
  // An outsized gap means the timer was paused, even if the document is visible when it fires.
  if (lagMs >= SUSPEND_GAP_MS) return "suspend-gap";
  return seen === "hidden" ? "hidden-gap" : "visible-stall";
}

/** Start once per webview; later calls do nothing. */
export function startPerfMonitor(log: PerfSink): void {
  if (started) return;
  started = true;

  // Long tasks. The time of the last one tells a real stall from a sleep gap in the heartbeat.
  let lastLongtaskAt = 0;
  try {
    if ("PerformanceObserver" in window) {
      const po = new PerformanceObserver((list) => {
        for (const e of list.getEntries()) {
          if (e.duration >= LONGTASK_MS) {
            lastLongtaskAt = performance.now();
            log("info", "perf_longtask", { ms: Math.round(e.duration), visibility: visibility() });
          }
        }
      });
      po.observe({ entryTypes: ["longtask"] });
    }
  } catch {
    /* longtask unsupported: the heartbeat below still catches stalls */
  }

  // Heartbeat: how late a 1s timer fires. The baseline is reset on every transition that can pause
  // the page, so a sleep and resume does not show up as a long stall.
  let last = performance.now();
  const resetHeartbeat = (source: string) => {
    last = performance.now();
    log("info", "perf_heartbeat_reset", { source, visibility: visibility() });
  };
  const onFocus = () => resetHeartbeat("focus");
  document.addEventListener("visibilitychange", () => resetHeartbeat("visibilitychange"));
  // Only a bfcache restore resets; pageshow also fires on the first load.
  window.addEventListener("pageshow", (e) => {
    if (e.persisted) resetHeartbeat("pageshow");
  });
  window.addEventListener("focus", onFocus);
  // WebView2 can emit `resume` after TrySuspend and Resume.
  window.addEventListener("resume", onFocus);
  setInterval(() => {
    const now = performance.now();
    const lag = now - last - HEARTBEAT_MS;
    last = now;
    const ms = Math.round(lag);
    const seen = visibility();
    let kind = classifyHeartbeatLag(lag, seen);
    // A long visible stall with no long task seen recently is a sleep or suspend gap.
    if (kind === "visible-stall" && now - lastLongtaskAt > HEARTBEAT_MS * 2 && lag >= HIDDEN_GAP_MS) {
      kind = "suspend-gap";
    }
    if (kind === "visible-stall") {
      log("warn", "perf_stall", { ms, visibility: seen });
    } else if (kind === "hidden-gap" && lag >= HIDDEN_GAP_MS) {
      log("info", "perf_hidden_gap", { ms });
    } else if (kind === "suspend-gap") {
      log("info", "perf_suspend_gap", { ms, visibility: seen });
    }
  }, HEARTBEAT_MS);

  // JS heap sampling, where the webview exposes performance.memory (WebView2).
  const mem = (performance as Performance & { memory?: PerfMemory }).memory;
  if (mem) {
    let peak = 0;
    setInterval(() => {
      const used = mem.usedJSHeapSize;
      if (used > peak * 1.25 || used - peak > 64 * 1024 * 1024) {
        peak = used;
        log("info", "perf_heap", {
          used_mb: Math.round(used / 1048576),
          limit_mb: Math.round(mem.jsHeapSizeLimit / 1048576),
        });
      }
    }, MEM_SAMPLE_MS);
  }

  log("info", "perf_monitor_started");
}

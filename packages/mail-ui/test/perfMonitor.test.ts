// A sleep once logged as a 1,323,295 ms "visible stall". The monitor is driven through its heartbeat
// timer with a hand-set clock; window and document are stand-ins that only accept listeners.
import { mock, test } from "node:test";
import assert from "node:assert/strict";
import { startPerfMonitor } from "../src/lib/perfMonitor";

test("only a short visible lag is reported as a stall; a long gap is a suspend", () => {
  const g = globalThis as any;
  const page = { visibilityState: "visible", addEventListener: () => undefined };
  g.window = { addEventListener: () => undefined };
  g.document = page;
  let clock = 0;
  mock.method(performance, "now", () => clock);
  mock.timers.enable({ apis: ["setInterval"] });
  try {
    const seen: string[] = [];
    startPerfMonitor((_level, event) => void seen.push(event));
    /** One heartbeat that fires `lag` ms late. */
    const beat = (lag: number, visibility = "visible") => {
      page.visibilityState = visibility;
      seen.length = 0;
      clock += 1000 + lag;
      mock.timers.tick(1000);
      return seen.join(" ");
    };
    assert.equal(beat(100), "");
    assert.equal(beat(500), "perf_stall");
    assert.equal(beat(500, "hidden"), "");
    assert.equal(beat(6000, "hidden"), "perf_hidden_gap");
    assert.equal(beat(60 * 60 * 1000), "perf_suspend_gap");
    assert.equal(beat(60 * 60 * 1000, "hidden"), "perf_suspend_gap");
  } finally {
    mock.timers.reset();
    mock.restoreAll();
    delete g.window;
    delete g.document;
  }
});

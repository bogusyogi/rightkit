// Runs against the compiled output (`pnpm test` builds it first). The browser and the dev server are fakes here, so
// the run loop's setup, refusal, teardown and results.json paths are real, and the per-journey page path is not covered.
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runBrowserJourneys } from "../dist/browser-journeys.js";
import { viteDevServerOptions } from "../dist/devserver.js";

const COVERAGE = "test coverage sentence";

function fixture() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rightkit-qa-journeys-"));
  const log = { lines: [], info(m) { this.lines.push(m); }, error(m) { this.lines.push(m); } };
  const counts = { server: 0, browser: 0 };
  const cleanup = () => rmSync(dir, { recursive: true, force: true });
  return { dir, log, counts, cleanup };
}

function baseOptions(f, overrides) {
  return {
    journeys: [{ name: "one", run() {} }, { name: "two", run() {} }],
    startServer: async () => {
      f.counts.server += 1;
      return { url: "http://127.0.0.1:1", stop: async () => ({ leftoverPids: [] }) };
    },
    launchBrowser: async () => {
      f.counts.browser += 1;
      return { wsEndpoint: "ws://127.0.0.1:1/unused", close: async () => ({ leftoverPids: [] }) };
    },
    pageUrl: (base) => `${base}/?qa=1`,
    outDir: path.join(f.dir, "evidence"),
    coverage: COVERAGE,
    label: "Sample",
    log: f.log,
    ...overrides,
  };
}

test("an unknown journey name is refused before the server or the browser starts", async () => {
  const f = fixture();
  try {
    await assert.rejects(runBrowserJourneys(baseOptions(f, { filter: "nope" })), /Unknown Sample journey: nope/);
    assert.deepEqual(f.counts, { server: 0, browser: 0 });
  } finally {
    f.cleanup();
  }
});

test("a server that fails to start is a (setup) failure: results.json is still written and the run is not ok", async () => {
  const f = fixture();
  try {
    const run = await runBrowserJourneys(baseOptions(f, {
      startServer: async () => { throw new Error("port busy"); },
    }));
    assert.equal(run.ok, false);
    assert.equal(run.results.length, 1);
    assert.equal(run.results[0].journey, "(setup)");
    assert.equal(run.results[0].status, "failed");
    assert.match(run.results[0].error, /port busy/);
    assert.equal(f.counts.browser, 0);
    const written = JSON.parse(readFileSync(path.join(run.outDir, "results.json"), "utf8"));
    assert.equal(written.coverage, COVERAGE);
    assert.equal(written.results[0].journey, "(setup)");
    assert.deepEqual(written.devLeftover, []);
    assert.ok(f.log.lines.some((line) => line.startsWith("[sample-qa] setup failed")));
  } finally {
    f.cleanup();
  }
});

test("a browser that fails to launch still stops the server, and the server's leftover processes fail the run", async () => {
  const f = fixture();
  let stopped = 0;
  try {
    const run = await runBrowserJourneys(baseOptions(f, {
      startServer: async () => ({ url: "http://127.0.0.1:1", stop: async () => { stopped += 1; return { leftoverPids: [4242] }; } }),
      launchBrowser: async () => { throw new Error("no chrome"); },
    }));
    assert.equal(stopped, 1, "the server is stopped exactly once");
    assert.equal(run.ok, false);
    assert.deepEqual(run.devLeftover, [4242]);
    assert.match(run.results[0].error, /no chrome/);
    const written = JSON.parse(readFileSync(path.join(run.outDir, "results.json"), "utf8"));
    assert.deepEqual(written.devLeftover, [4242]);
  } finally {
    f.cleanup();
  }
});

test("viteDevServerOptions runs the app's Vite bin on loopback with a strict port and the given environment", () => {
  const options = viteDevServerOptions({
    root: "/app",
    env: { VITE_EXAMPLE: "1" },
    portFloor: 1435,
    readinessPaths: ["/?qa=1", "/src/main.tsx"],
    totalTimeoutMs: 30_000,
  });
  assert.equal(options.command, process.execPath);
  assert.deepEqual(options.args.slice(1), ["--host", "127.0.0.1", "--port", "{port}", "--strictPort"]);
  assert.equal(options.args[0], path.join("/app", "node_modules", "vite", "bin", "vite.js"));
  assert.equal(options.cwd, "/app");
  assert.deepEqual(options.env, { VITE_EXAMPLE: "1" });
  assert.equal(options.portFloor, 1435);
  assert.deepEqual(options.readiness.urls(9000), ["http://127.0.0.1:9000/?qa=1", "http://127.0.0.1:9000/src/main.tsx"]);
  assert.equal(options.readiness.totalTimeoutMs, 30_000);
});

// Real-browser driver for the e2e files: headless, muted Chrome for Testing through @rightkit/qa-chrome, driven over
// the DevTools protocol (Node's WebSocket), against a harness served from a temporary folder on loopback.
// One browser per file; it is closed and the folder removed also when setup or a test fails.
import { findChromeForTesting, launchChromeForTesting } from "@rightkit/qa-chrome";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, extname, join, normalize } from "node:path";
import { after, before } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
export const pkgRoot = join(here, "..");
const MIME = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".json": "application/json" };
const pause = (ms) => new Promise((r) => setTimeout(r, ms));

function serveDir(dir) {
  return new Promise((resolve, reject) => {
    const server = createServer((req, res) => {
      const path = normalize(decodeURIComponent((req.url ?? "/").split("?")[0])).replace(/^(\.\.[/\\])+/, "");
      let file = join(dir, path);
      if (!existsSync(file) || statSync(file).isDirectory()) file = join(dir, "index.html");
      if (!existsSync(file)) return void res.writeHead(404).end();
      res.setHeader("content-type", MIME[extname(file)] ?? "application/octet-stream");
      res.end(readFileSync(file));
    });
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve({ server, origin: `http://127.0.0.1:${server.address().port}` }));
  });
}

/** Bundle e2e/harness with the package's vite. `dev` bundles React's development build (StrictMode double effects). */
export function buildHarness(out, { dev = false } = {}) {
  execFileSync(process.execPath, [join(pkgRoot, "node_modules/vite/bin/vite.js"), "build", "--config", join(here, "harness/vite.config.mjs"), "--logLevel", "warn"], {
    cwd: pkgRoot,
    env: { ...process.env, RK_HARNESS_OUT: out, ...(dev ? { RK_HARNESS_DEV: "1" } : {}) },
    stdio: "pipe",
  });
}

/** Retry an assertion until it passes; the last failure is thrown after `timeoutMs`. */
export async function eventually(check, timeoutMs = 5000) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    try {
      return await check();
    } catch (error) {
      if (Date.now() > end) throw error;
      await pause(30);
    }
  }
}

export const has = (actual, part, message) => assert.ok(actual.includes(part), `${message ?? ""} expected ${JSON.stringify(actual)} to include ${JSON.stringify(part)}`);
export const lacks = (actual, part, message) => assert.ok(!actual.includes(part), `${message ?? ""} expected ${JSON.stringify(actual)} not to include ${JSON.stringify(part)}`);

const MOD = { alt: 1, ctrl: 2, meta: 4, shift: 8 };
const KEYS = {
  Enter: { code: "Enter", vk: 13, text: "\r" },
  Escape: { code: "Escape", vk: 27 },
  Tab: { code: "Tab", vk: 9 },
  Backspace: { code: "Backspace", vk: 8 },
  ArrowDown: { code: "ArrowDown", vk: 40 },
  ArrowUp: { code: "ArrowUp", vk: 38 },
  Home: { code: "Home", vk: 36 },
  End: { code: "End", vk: 35 },
  "\\": { code: "Backslash", vk: 220, text: "\\" },
  "?": { code: "Slash", vk: 191, text: "?" },
  "/": { code: "Slash", vk: 191, text: "/" },
};
function keyInfo(key) {
  if (KEYS[key]) return KEYS[key];
  if (/^[a-z]$/i.test(key)) return { code: `Key${key.toUpperCase()}`, vk: key.toUpperCase().charCodeAt(0), text: key };
  if (/^[0-9]$/.test(key)) return { code: `Digit${key}`, vk: key.charCodeAt(0), text: key };
  return { code: key, vk: 0, text: key.length === 1 ? key : undefined };
}

async function attach(port) {
  const target = await (await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT", signal: AbortSignal.timeout(10_000) })).json();
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("DevTools socket did not open")), 10_000);
    ws.onopen = () => void (clearTimeout(timer), resolve());
    ws.onerror = () => void (clearTimeout(timer), reject(new Error("DevTools socket error")));
  });
  let id = 0;
  const pending = new Map();
  ws.onmessage = (event) => {
    const msg = JSON.parse(String(event.data));
    const p = pending.get(msg.id);
    if (!p) return;
    pending.delete(msg.id);
    clearTimeout(p.timer);
    if (msg.error) p.reject(new Error(msg.error.message));
    else p.resolve(msg.result);
  };
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const n = ++id;
      const timer = setTimeout(() => reject(new Error(`DevTools ${method} got no answer`)), 15_000);
      pending.set(n, { resolve, reject, timer });
      ws.send(JSON.stringify({ id: n, method, params }));
    });
  await send("Page.enable");
  await send("Runtime.enable");

  const mouse = (params) => send("Input.dispatchMouseEvent", params);
  const page = {
    async goto(url) {
      await send("Page.navigate", { url });
      await page.waitFor("window.__ready === true", 15_000);
    },
    async eval(expression) {
      const r = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
      if (r.exceptionDetails) throw new Error(`eval failed: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}`);
      return r.result.value;
    },
    /** Let React render and run its effects. The timer bounds it: headless Chrome can stall frames. */
    frames: () => page.eval("new Promise((r) => { requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r))); setTimeout(r, 100); })"),
    async press(key, mods = []) {
      const info = keyInfo(key);
      const modifiers = mods.reduce((n, m) => n | MOD[m], 0);
      const common = { key, code: info.code, windowsVirtualKeyCode: info.vk, nativeVirtualKeyCode: info.vk, modifiers };
      const printable = info.text !== undefined && !(modifiers & (MOD.ctrl | MOD.meta));
      await send("Input.dispatchKeyEvent", { type: printable ? "keyDown" : "rawKeyDown", ...common, ...(printable ? { text: info.text } : {}) });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...common });
      await page.frames();
    },
    async type(text) {
      await send("Input.insertText", { text });
      await page.frames();
    },
    /** The element's box, once it exists. */
    async rect(selector) {
      await page.waitFor(`document.querySelector(${JSON.stringify(selector)})`);
      return page.eval(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; })()`);
    },
    async clickAt(x, y, button = "left") {
      await mouse({ type: "mouseMoved", x, y });
      await mouse({ type: "mousePressed", x, y, button, clickCount: 1, buttons: button === "left" ? 1 : 2 });
      await mouse({ type: "mouseReleased", x, y, button, clickCount: 1 });
      await page.frames();
    },
    /** Press, move, release: a real drag, so the click target is the common ancestor. */
    async drag(x1, y1, x2, y2) {
      await mouse({ type: "mouseMoved", x: x1, y: y1 });
      await mouse({ type: "mousePressed", x: x1, y: y1, button: "left", clickCount: 1, buttons: 1 });
      await mouse({ type: "mouseMoved", x: (x1 + x2) / 2, y: (y1 + y2) / 2, buttons: 1 });
      await mouse({ type: "mouseMoved", x: x2, y: y2, buttons: 1 });
      await mouse({ type: "mouseReleased", x: x2, y: y2, button: "left", clickCount: 1 });
      await page.frames();
    },
    async moveTo(x, y) {
      await mouse({ type: "mouseMoved", x, y });
      await page.frames();
    },
    async click(selector, button = "left") {
      const r = await page.rect(selector);
      await page.clickAt(r.x + r.width / 2, r.y + r.height / 2, button);
    },
    setViewport: (width, height) => send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2, mobile: false }),
    setColorScheme: (value) => send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }] }),
    setReducedMotion: (value) => send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value }] }),
    async waitFor(expression, timeoutMs = 5000) {
      const end = Date.now() + timeoutMs;
      for (;;) {
        if (await page.eval(`Boolean(${expression})`).catch(() => false)) return;
        if (Date.now() > end) throw new Error(`timed out after ${timeoutMs} ms waiting for: ${expression}`);
        await pause(30);
      }
    },
    /** Only for "this must NOT happen": there is no condition to await, so give it `ms` to happen. */
    quiet: (ms) => pause(ms),
  };
  return { page, disconnect: () => ws.close() };
}

/**
 * Register the file's one browser. `prepare(dir)` fills the served temporary folder. The returned object holds
 * `page` and `origin` once the tests run.
 */
export function useBrowser(prepare) {
  const ctx = { page: undefined, origin: "" };
  let dir;
  let server;
  let browser;
  let disconnect;
  const cleanup = async () => {
    try {
      disconnect?.();
      if (browser) {
        const closing = browser;
        browser = undefined;
        const report = await closing.close();
        assert.ok(report.exited && report.profileRemoved, `Chrome for Testing did not close cleanly: ${JSON.stringify(report)}`);
      }
    } finally {
      server?.closeAllConnections();
      server?.close();
      server = undefined;
      if (dir) rmSync(dir, { recursive: true, force: true });
      dir = undefined;
    }
  };
  before(async () => {
    const found = findChromeForTesting();
    if (!found.path) throw new Error(`Chrome for Testing is missing: ${String(found.reason).replace(/\s+/g, " ")}`);
    try {
      dir = mkdtempSync(join(tmpdir(), "rk-react-shell-e2e-"));
      await prepare(dir);
      ({ server, origin: ctx.origin } = await serveDir(dir));
      browser = await launchChromeForTesting({
        executablePath: found.path,
        profilePrefix: "rk-react-shell-cft-",
        args: [
          "--disable-gpu",
          "--hide-scrollbars=false",
          "--window-size=1100,720",
          // No address but the loopback harness: Chrome's own update and sync traffic stays off too.
          "--disable-background-networking",
          "--disable-component-update",
          "--disable-sync",
          "--no-proxy-server",
          "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ],
      });
      ({ page: ctx.page, disconnect } = await attach(browser.port));
    } catch (error) {
      await cleanup();
      throw error;
    }
  }, { timeout: 180_000 });
  after(cleanup, { timeout: 90_000 });
  return ctx;
}

// The control door's page probe (crates/rightkit-qa-host/src/page_probe.js) in a real Chrome, run the way the door
// runs it on Windows. Skips with a message when Chrome for Testing is not installed on this computer.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import http from "node:http";
import test from "node:test";
import { connectCdp } from "../dist/cdp.js";
import { findChromeForTesting, launchChromeForTesting } from "../dist/chrome.js";

const PROBE = readFileSync(new URL("../../../crates/rightkit-qa-host/src/page_probe.js", import.meta.url), "utf8").trimEnd();
const DOOR = readFileSync(new URL("../../../crates/rightkit-qa-host/src/service/probe.rs", import.meta.url), "utf8");
const SECRET = /const SECRET_SELECTORS: &str = "([^"]+)"/.exec(DOOR)[1];
const PIXELS = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"/>');
const PAGE = `<!doctype html><title>probe</title>
<style>#text{font-size:28px;line-height:30px;transition:color 150ms} #box{height:100px;overflow-y:auto}</style>
<div id="box"><div id="edit" contenteditable><p>first line</p><p id="text">second line</p></div><div style="height:2000px"></div></div>
<label for="unlock">Master <b>password</b></label><input id="unlock" type="password" value="hidden-1" placeholder="Not this" title="hidden-2">
<label>Recovery key <code data-rk-secret>hidden-3</code><input type="password" value="hidden-4"></label>
<span id="pin-name">PIN</span><input type="password" aria-labelledby="pin-name" value="hidden-5">
<input type="password" placeholder="Only a hint" value="hidden-6"><code data-rk-secret tabindex="0" title="hidden-7">hidden-8</code>
<p id="other">other</p><img id="ok" src="${PIXELS}"><img id="broken" src="data:image/png,nothing">
<iframe id="open" srcdoc="<p id='inner' style='color:rgb(12, 34, 56);font-size:33px'>inside</p>"></iframe>
<iframe id="shut" sandbox="allow-scripts" srcdoc="<p>hidden</p>"></iframe>`;

const chrome = findChromeForTesting();

test("the page probe answers", { skip: chrome.path ? false : `Chrome for Testing is not installed: ${chrome.reason ?? ""}` }, async (t) => {
  const server = http.createServer((req, res) => {
    const headers = { "content-type": "text/html" };
    if (req.url === "/strict") headers["content-security-policy"] = "script-src 'self'";
    res.writeHead(200, headers).end(PAGE);
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const browser = await launchChromeForTesting({ executablePath: chrome.path });
  const cdp = await connectCdp(browser.wsEndpoint);
  t.after(async () => {
    cdp.close();
    await browser.close();
    server.close();
  });

  async function open(path) {
    const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
    await cdp.send("Page.enable", {}, sessionId);
    const loaded = new Promise((done) => cdp.on("Page.loadEventFired", done, sessionId));
    await cdp.send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}${path}` }, sessionId);
    await loaded;
    const run = async (expression) => {
      const params = { expression, returnByValue: true, awaitPromise: true, allowUnsafeEvalBlockedByCSP: false };
      const { result, exceptionDetails } = await cdp.send("Runtime.evaluate", params, sessionId);
      assert.equal(exceptionDetails, undefined, JSON.stringify(exceptionDetails));
      return result.value;
    };
    const ask = async (request) => {
      const literal = JSON.stringify(JSON.stringify({ secret: [], ...request }));
      return JSON.parse(await run(`${PROBE}(JSON.parse(${literal}))`));
    };
    return { run, ask };
  }

  const page = await open("/");
  const at = (selector) => ({ locator: { selector } });
  const one = async (selector, more = {}) => {
    const reply = await page.ask({ op: "dom", all: false, ...at(selector), ...more });
    assert.equal(reply.error, undefined, JSON.stringify(reply));
    return reply.matches[0];
  };
  const select = (from, to = from) => page.run(`(() => { const n = document.querySelector('#text').firstChild;
    document.querySelector('#edit').focus(); getSelection().setBaseAndExtent(n, ${from}, n, ${to}); return true; })()`);

  await t.test("caret: its place in the text, whether anything is selected, and nothing outside the element", async () => {
    await select(6);
    const caret = await page.ask({ op: "caret", ...at("#edit") });
    assert.deepEqual([caret.inside, caret.offset, caret.collapsed, caret.focused], [true, "first line".length + 6, true, true]);
    assert.equal((await page.ask({ op: "caret", ...at("#text") })).offset, 6);
    await select(0, 6);
    assert.equal((await page.ask({ op: "caret", ...at("#text") })).collapsed, false);
    const outside = await page.ask({ op: "caret", ...at("#other") });
    assert.deepEqual([outside.inside, outside.offset, outside.focused], [false, null, false]);
  });

  await t.test("dom: the scroll offset of the box that scrolls the element", async () => {
    await page.run("document.querySelector('#box').scrollTop = 240; true");
    const { scroll } = await one("#text");
    assert.deepEqual([scroll.top, scroll.clientHeight], [240, 100]);
    assert.ok(scroll.height > 2000);
  });

  await t.test("dom: a decoded picture, a broken one, and the text styles", async () => {
    assert.deepEqual((await one("#ok")).image, { complete: true, naturalWidth: 16, naturalHeight: 8 });
    assert.equal((await one("#broken")).image.naturalWidth, 0);
    const { style } = await one("#text", { styles: ["font-size", "line-height", "transition-duration"] });
    assert.deepEqual(style, { "font-size": "28px", "line-height": "30px", "transition-duration": "0.15s" });
  });

  await t.test("frame: reads a frame the page can read and refuses one it cannot", async () => {
    const inner = await one("#inner", { frame: "#open", styles: ["color", "font-size"] });
    assert.deepEqual(inner.style, { color: "rgb(12, 34, 56)", "font-size": "33px" });
    const shut = await page.ask({ op: "dom", all: false, frame: "#shut", ...at("p") });
    assert.equal(shut.error?.code, "frame_unreadable", JSON.stringify(shut));
    const none = await page.ask({ op: "dom", all: false, frame: "#absent", ...at("p") });
    assert.equal(none.error?.code, "frame_not_found", JSON.stringify(none));
  });

  await t.test("ax: a masked field has the name of its label, and nothing secret is in the answer", async () => {
    const { nodes } = await page.ask({ op: "ax", secret: SECRET });
    const named = nodes.filter((n) => n.role === "textbox" || n.role === "code").map((n) => n.name);
    assert.deepEqual(named, ["Master password", "Recovery key", "PIN", "Only a hint", ""]);
    assert.doesNotMatch(JSON.stringify(nodes), /hidden-/);
  });

  await t.test("errors: uncaught errors and rejections after the first order", async () => {
    assert.deepEqual(await page.ask({ op: "errors" }), { ok: true, started: true, errors: [] });
    await page.run("setTimeout(() => { throw new Error('lost one'); }); Promise.reject(new Error('lost two')); new Promise((r) => setTimeout(r, 100)).then(() => true)");
    const { started, errors } = await page.ask({ op: "errors" });
    assert.equal(started, false);
    assert.deepEqual(errors.map((e) => e.kind).sort(), ["error", "unhandledrejection"]);
    assert.match(JSON.stringify(errors), /lost one.*lost two|lost two.*lost one/);
  });

  // Before another page opens over this one: a page in the background paints no frames.
  await t.test("timing: a blocked frame names the function and the file, never the page's own address", async () => {
    await page.ask({ op: "timing" });
    // A script of the page itself: code run through the debugger has no file or function name.
    await page.run("const tag = document.createElement('script'); tag.textContent = 'function slowOne() { const end = performance.now() + 200; while (performance.now() < end); } requestAnimationFrame(slowOne)'; document.head.append(tag); new Promise((r) => setTimeout(r, 600)).then(() => true)");
    const { longFrames } = await page.ask({ op: "timing" });
    const slow = longFrames.flatMap((f) => f.scripts).find((s) => s.fn === "slowOne");
    assert.ok(slow && slow.duration >= 190, JSON.stringify(longFrames));
    assert.doesNotMatch(JSON.stringify(longFrames), /https?:|127\.0\.0\.1/);
  });

  await t.test("script_policy: a strict page refuses all three, a page with no policy refuses none", async () => {
    const strict = await (await open("/strict")).ask({ op: "script_policy", sliceMs: 5000 });
    assert.deepEqual([strict.evalRefused, strict.functionRefused], [true, true]);
    assert.deepEqual([strict.remoteScript.decided, strict.remoteScript.loaded], [true, false]);
    assert.ok(strict.remoteScript.violations.every((v) => v.startsWith("script-src")), JSON.stringify(strict));
    const lax = await page.ask({ op: "script_policy", sliceMs: 1000 });
    assert.deepEqual([lax.evalRefused, lax.functionRefused, lax.remoteScript.violations], [false, false, []]);
  });

  await t.test("storage_clear empties the page's local storage", async () => {
    await page.run("localStorage.setItem('kept', '1'); true");
    await page.ask({ op: "storage_clear" });
    assert.equal(await page.run("localStorage.length"), 0);
  });
});

// The Motion setting against the shipped stylesheet, in a real Chrome. Skips with a message when Chrome for Testing
// is not installed on this computer.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { connectCdp, findChromeForTesting, launchChromeForTesting } from "@rightkit/qa";

const CSS = readFileSync(new URL("../src/styles/index.css", import.meta.url), "utf8");
const chrome = findChromeForTesting();

test("app chrome fades unless motion is reduced", { skip: chrome.path ? false : "Chrome for Testing is not installed" }, async (t) => {
  const browser = await launchChromeForTesting({ executablePath: chrome.path });
  const cdp = await connectCdp(browser.wsEndpoint);
  t.after(async () => {
    cdp.close();
    await browser.close();
  });
  const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
  const run = async (expression) => {
    const { result, exceptionDetails } = await cdp.send("Runtime.evaluate", { expression, returnByValue: true }, sessionId);
    assert.equal(exceptionDetails, undefined, JSON.stringify(exceptionDetails));
    return result.value;
  };
  await run(`document.head.append(Object.assign(document.createElement("style"), { textContent: ${JSON.stringify(CSS)} }));
    document.body.innerHTML = '<div class="vr-chrome">chrome</div>'; true`);

  /** The longest transition of the app chrome, in milliseconds. */
  const longest = async (setting, system) => {
    await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: system }] }, sessionId);
    return run(`document.documentElement.dataset.motion = ${JSON.stringify(setting)};
      Math.max(...getComputedStyle(document.querySelector(".vr-chrome")).transitionDuration.split(",").map((d) => parseFloat(d) * 1000))`);
  };
  assert.ok((await longest("system", "no-preference")) >= 100);
  assert.ok((await longest("system", "reduce")) < 1);
  assert.ok((await longest("full", "reduce")) >= 100);
  assert.ok((await longest("reduce", "no-preference")) < 1);
});

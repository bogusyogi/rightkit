// The extension built over this package, loaded unpacked in a real Chromium under its own CSP, against a stand-in native
// host that verifies every signature. It proves what Node cannot: the WebAssembly loads in a service worker under
// 'wasm-unsafe-eval', the pairing key is kept in IndexedDB, cannot be exported and survives a browser restart with its
// counter, the content script and background talk, and a fill from the action popup lands in the page.
//
// Run after `pnpm run build`: `node scripts/chromium-check.mjs`. Uses the Playwright that is installed.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, createPublicKey, generateKeyPairSync, verify } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { buildExtension } from "../dist/build/index.js";
import { ATTACKS, FRAME, framedPopup, OTHER_SITE } from "./attack-pages.mjs";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const { chromium } = (() => {
  for (const load of [
    () => require("playwright"),
    () => require(join(pkg, "..", "..", "node_modules", "playwright")),
    () => require(join(execFileSync("pnpm", ["root", "-g"], { encoding: "utf8" }).trim(), "playwright")),
  ]) {
    try {
      return load();
    } catch {
      // Try next local/pnpm resolution location.
    }
  }
  throw new Error("playwright not found in local node_modules or pnpm global root");
})();
const work = mkdtempSync(join(tmpdir(), "vault-extension-chromium-"));
const root = join(work, "extension");
const dist = join(root, "dist");
const profile = join(work, "profile");
const log = join(work, "host.log");
const HOST = "com.rightkit.check";
const SITE = "https://site.example";

// A fixed public key gives the unpacked extension a known id.
const der = generateKeyPairSync("rsa", { modulusLength: 2048 }).publicKey.export({ type: "spki", format: "der" });
const id = [...createHash("sha256").update(der).digest("hex").slice(0, 32)].map((c) => String.fromCharCode(97 + Number.parseInt(c, 16))).join("");

mkdirSync(dist, { recursive: true });
writeFileSync(join(root, "manifest.json"), JSON.stringify({
  manifest_version: 3, name: "check", version: "1", key: der.toString("base64"),
  permissions: ["nativeMessaging", "webNavigation", "activeTab", "scripting"],
  host_permissions: [`${SITE}/*`],
  background: { service_worker: "background.js", type: "module" },
  content_scripts: [{ matches: [`${SITE}/*`], js: ["content.js"] }],
  action: { default_popup: "popup.html" },
  content_security_policy: { extension_pages: "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; object-src 'none'" },
}));
writeFileSync(join(root, "popup.html"), '<!doctype html><body><script src="popup.js" type="module"></script></body>\n');
writeFileSync(join(dist, "background.js"), `
import { extensionApi, startBackground, webCryptoSigner } from "@rightkit/vault-extension-core";
const signer = webCryptoSigner();
globalThis.signer = signer;
const labels = {};
startBackground(extensionApi(), { hostName: "${HOST}", popupPage: "popup.html", signer, offers: { badge: "+" },
  gesturePageScript: "content.js", cardLabels: labels, addressLabels: labels });
`);
writeFileSync(join(dist, "popup.js"), `
import { extensionApi, startPopup } from "@rightkit/vault-extension-core";
globalThis.views = [];
void startPopup(extensionApi(), { close: () => {}, onView: (view) => {
  globalThis.views.push(view.kind + (view.code ?? ""));
  if (view.kind === "ready" && !globalThis.pressed) { globalThis.pressed = true; view.logins[0]?.fill(); }
} });
`);
writeFileSync(join(dist, "content.js"), `
(() => { const api = pageRules.extensionApi(); pageRules.startPageAgent({ runtime: api.runtime, showBanner: () => {} }); })();
`);
buildExtension({
  root, assets: ["manifest.json", "popup.html"], modules: ["background.js", "popup.js"],
  contentScript: "content.js", alsoInjected: true, files: ["popup.js"], coreDist: join(pkg, "dist"),
});

// The stand-in host: Chromium's framing, and the app's own checks of a signed request.
const hostScript = join(work, "host.mjs");
writeFileSync(hostScript, `#!${process.execPath}
import { appendFileSync } from "node:fs";
const answers = {
  pair: () => ({ state: "paired", code: "000000" }),
  lockdown: () => ({ locked: false, agent_sessions: 0, epoch: 1 }),
  status: () => ({ exists: true, unlocked: true }),
  matches: () => ({ items: [{ id: "i1", title: "One", username: "sam" }] }),
  profiles: () => ({ items: [] }),
  gesture: () => ({ token: "once", expires_in: 15 }),
  fill: () => ({ username: "sam", password: "synthetic-pass" }),
  "popup.offer": () => ({ kind: "new", title: "" }),
};
let buffer = Buffer.alloc(0);
process.stdin.on("data", (chunk) => {
  buffer = Buffer.concat([buffer, chunk]);
  while (buffer.length >= 4 && buffer.length >= 4 + buffer.readUInt32LE(0)) {
    const message = JSON.parse(buffer.subarray(4, 4 + buffer.readUInt32LE(0)).toString());
    buffer = buffer.subarray(4 + buffer.readUInt32LE(0));
    appendFileSync(${JSON.stringify(log)}, JSON.stringify(message) + "\\n");
    const method = message.method === "signed" ? JSON.parse(message.params.body).method : message.method;
    const reply = Buffer.from(JSON.stringify({ v: 1, id: message.id, ok: true, result: answers[method]?.() ?? {} }));
    const length = Buffer.alloc(4);
    length.writeUInt32LE(reply.length);
    process.stdout.write(Buffer.concat([length, reply]));
  }
});
`);
chmodSync(hostScript, 0o755);
mkdirSync(join(profile, "NativeMessagingHosts"), { recursive: true });
writeFileSync(join(profile, "NativeMessagingHosts", `${HOST}.json`), JSON.stringify({
  name: HOST, description: "check", path: hostScript, type: "stdio", allowed_origins: [`chrome-extension://${id}/`],
}));

async function launch() {
  const context = await chromium.launchPersistentContext(profile, {
    channel: "chromium",
    args: [`--disable-extensions-except=${dist}`, `--load-extension=${dist}`, "--no-sandbox"],
  });
  await context.route(`${SITE}/**`, (route) => {
    const path = new URL(route.request().url()).pathname;
    const attack = path.startsWith("/attack/") ? ATTACKS[Number(path.slice(8))]?.html : undefined;
    return route.fulfill({
      contentType: "text/html",
      body: attack ?? (path === "/framed-popup" ? framedPopup(id) :
        '<!doctype html><form action="/in" onsubmit="return false"><input id="u" autocomplete="username"><input id="p" type="password" autocomplete="current-password"><button id="go">Sign in</button></form>'),
    });
  });
  await context.route(`${OTHER_SITE}/**`, (route) => route.fulfill({ contentType: "text/html", body: FRAME }));
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  assert.equal(new URL(worker.url()).host, id);
  return { context, worker };
}

function checkSigned(signed, counter) {
  const raw = Buffer.from(signed.key, "base64");
  assert.equal(raw.length, 65);
  const key = createPublicKey({ format: "jwk", key: { kty: "EC", crv: "P-256", x: raw.subarray(1, 33).toString("base64url"), y: raw.subarray(33).toString("base64url") } });
  const signature = Buffer.from(signed.signature, "base64");
  assert.equal(signature.length, 64);
  assert.ok(verify("sha256", Buffer.from(signed.body), { key, dsaEncoding: "ieee-p1363" }, signature), "signature");
  const body = JSON.parse(signed.body);
  assert.deepEqual(Object.keys(body), ["method", "params", "counter"]);
  if (counter !== undefined) assert.equal(body.counter, counter);
  return body.counter;
}

const sign = (worker) => worker.evaluate(async () => {
  for (let tries = 0; !globalThis.signer && tries < 100; tries += 1) await new Promise((r) => setTimeout(r, 50));
  return globalThis.signer.sign("status", {});
});
const kept = (worker) => worker.evaluate(() => new Promise((resolve, reject) => {
  const open = indexedDB.open("vault-pairing", 1);
  open.onerror = () => reject(open.error);
  open.onsuccess = () => {
    const request = open.result.transaction("pairing").objectStore("pairing").get("key");
    request.onsuccess = async () => {
      const { keys, counter } = request.result;
      const exported = await crypto.subtle.exportKey("pkcs8", keys.privateKey).then(() => true, () => false);
      open.result.close();
      resolve({ counter, extractable: keys.privateKey.extractable, usages: keys.privateKey.usages, exported });
    };
  };
}));

try {
  let { context, worker } = await launch();
  const first = await sign(worker);
  checkSigned(first, 1);
  checkSigned(await sign(worker), 2);
  assert.deepEqual(await kept(worker), { counter: 2, extractable: false, usages: ["sign"], exported: false });
  console.log("pass: signing and storage in the service worker");
  await context.close();

  ({ context, worker } = await launch());
  const again = await sign(worker);
  assert.equal(again.key, first.key);
  checkSigned(again, 3);
  console.log("pass: the key and counter survive a restart");

  const page = context.pages()[0] ?? (await context.newPage());
  await page.goto(`${SITE}/login`);
  await page.bringToFront();
  // A sign-in the person submits is offered: the content script's facts judged in the background.
  await page.waitForTimeout(500);
  await page.fill("#u", "sam");
  await page.fill("#p", "synthetic-pass");
  await page.click("#go");
  await page.waitForTimeout(1000);
  const sent = () => readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line));
  const offer = sent().filter((m) => m.method === "signed").map((m) => JSON.parse(m.params.body)).find((b) => b.method === "popup.offer");
  assert.deepEqual(offer?.params, { origin: SITE, username: "sam", password: "synthetic-pass" });
  console.log("pass: a submitted login reaches the app as offered");
  await page.fill("#u", "");
  await page.fill("#p", "");

  const opened = context.waitForEvent("page", { timeout: 10_000 }).catch(() => null);
  const popupError = await worker.evaluate(() => chrome.action.openPopup().then(() => null, (error) => String(error)));
  await opened;
  await page.waitForTimeout(2500);
  if (popupError !== null) {
    console.log(`not run: fill from the action popup (${popupError})`);
  } else {
    assert.equal(await page.inputValue("#p"), "synthetic-pass");
    assert.equal(await page.inputValue("#u"), "sam");
    console.log("pass: a fill chosen in the action popup is written into the page");
  }
  // The attacks mean something only after the control above: the same popup fills an honest page.
  if (popupError !== null) {
    console.log("not run: clickjacking pages (no action popup)");
  } else {
    for (const open of context.pages()) if (open !== page) await open.close();
    const methods = () => sent().map((m) => (m.method === "signed" ? JSON.parse(m.params.body).method : m.method));
    const secrets = () => methods().filter((method) => method === "fill" || method === "totp").length;
    for (const [index, attack] of ATTACKS.entries()) {
      const before = secrets();
      await page.goto(`${SITE}/attack/${index}`);
      await page.bringToFront();
      await page.waitForTimeout(500);
      if (attack.choose) {
        const popup = context.waitForEvent("page", { timeout: 10_000 });
        await worker.evaluate(() => chrome.action.openPopup());
        const shown = await popup;
        await shown.waitForFunction(() => globalThis.views?.some((view) => view.startsWith("refused")), null, { timeout: 10_000 });
        await shown.close();
      } else {
        await page.waitForTimeout(1500);
      }
      assert.equal(secrets(), before, `${attack.name}: a secret was asked for`);
      for (const frame of page.frames()) {
        const values = await frame.locator("input").evaluateAll((inputs) => inputs.map((input) => input.value));
        assert.ok(values.every((value) => value === ""), `${attack.name}: ${values}`);
      }
      console.log(`pass: no fill, ${attack.name}`);
    }
    await page.goto(`${SITE}/framed-popup`);
    await page.waitForTimeout(1000);
    assert.ok(!page.frames().some((frame) => frame.url() === `chrome-extension://${id}/popup.html`), "the popup was framed");
    console.log("pass: a page cannot frame the popup");
  }

  let counter = 0;
  for (const message of sent().filter((m) => m.method === "signed")) {
    const next = checkSigned(message.params);
    assert.ok(next > counter, "counters rise");
    counter = next;
  }
  console.log(`pass: ${counter} signed requests verified, counters rising`);
  await context.close();
} finally {
  rmSync(work, { recursive: true, force: true });
}

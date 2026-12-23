// Each case loads a fresh module instance (a new URL), since detection is cached per module. The Tauri host is
// stood in by the globals it injects; without them plugin-os throws, which is the "outside Tauri" path.
import { afterEach, describe, it } from "node:test";
import assert from "node:assert/strict";

const g = globalThis as any;
const realNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator")!;
let instance = 0;
const fresh = (entry: "index" | "qa"): Promise<any> => import(`./${entry}.js?instance=${instance++}`);

const MAC = { platform: "MacIntel", userAgent: "Mozilla/5.0 (Macintosh)" };
const WIN = { platform: "Win32", userAgent: "Mozilla/5.0 (Windows NT 10.0)" };
const browser = (value: object) => Object.defineProperty(globalThis, "navigator", { value, configurable: true });
const nativeHost = (platform: string) => {
  g.window = { __TAURI_OS_PLUGIN_INTERNALS__: { platform } };
};

afterEach(() => {
  Object.defineProperty(globalThis, "navigator", realNavigator);
  delete g.window;
  delete g.__TAURI_INTERNALS__;
  delete g.__RIGHTKIT_PLATFORM__;
  delete g.__RIGHTKIT_QA_PLATFORM__;
});

describe("host platform detection", () => {
  it("outside Tauri, falls back to the browser's report", async () => {
    for (const [nav, expected] of [[MAC, "macos"], [WIN, "windows"]] as const) {
      browser(nav);
      const { getPlatform, loadPlatform } = await fresh("index");
      assert.equal(getPlatform(), expected);
      assert.equal(await loadPlatform(), expected);
    }
  });

  it("inside Tauri, reads the browser report until plugin-os loads, then the native value", async () => {
    browser(WIN);
    nativeHost("macos");
    const { getPlatform, loadPlatform } = await fresh("index");
    assert.equal(getPlatform(), "windows");
    assert.equal(await loadPlatform(), "macos");
    assert.equal(getPlatform(), "macos");
  });

  it("reads a host-injected string synchronously and ignores a non-string", async () => {
    browser(MAC);
    g.__RIGHTKIT_PLATFORM__ = "win";
    const injected = await fresh("index");
    assert.equal(injected.getPlatform(), "windows");
    assert.equal(await injected.loadPlatform(), "windows");
    g.__RIGHTKIT_PLATFORM__ = 3;
    const ignored = await fresh("index");
    assert.equal(ignored.getPlatform(), "macos");
    await ignored.loadPlatform();
  });

  it("lets the native value win over a disagreeing injected one, with one warning; none when they agree", async () => {
    const real = console.warn;
    let warnings = 0;
    console.warn = () => void warnings++;
    try {
      browser(WIN);
      g.__RIGHTKIT_PLATFORM__ = "windows";
      nativeHost("macos");
      const { getPlatform, loadPlatform } = await fresh("index");
      assert.equal(getPlatform(), "windows");
      assert.equal(await loadPlatform(), "macos");
      assert.equal(getPlatform(), "macos");
      assert.equal(warnings, 1);

      g.__RIGHTKIT_PLATFORM__ = "linux";
      nativeHost("linux");
      assert.equal(await (await fresh("index")).loadPlatform(), "linux");
      assert.equal(warnings, 1);
    } finally {
      console.warn = real;
    }
  });

  it("uses the configured fallback only when the result would be unknown", async () => {
    browser(MAC);
    nativeHost("android");
    assert.equal(await (await fresh("index")).loadPlatform(), "unknown");
    const fallback = await fresh("index");
    fallback.configurePlatform({ fallbackPlatform: "linux" });
    assert.equal(await fallback.loadPlatform(), "linux");
    assert.equal(fallback.getPlatform(), "linux");

    nativeHost("windows");
    const known = await fresh("index");
    known.configurePlatform({ fallbackPlatform: "linux" });
    assert.equal(await known.loadPlatform(), "windows");

    delete g.window;
    browser({ platform: "", userAgent: "Mozilla/5.0 (X11)" });
    const report = await fresh("index");
    report.configurePlatform({ fallbackPlatform: "windows" });
    assert.equal(report.getPlatform(), "windows");
    await report.loadPlatform();
  });

  it("builds the initialization script from the normalised platform only", async () => {
    const { platformInitializationScript } = await fresh("index");
    assert.equal(platformInitializationScript("mac"), 'window.__RIGHTKIT_PLATFORM__ = "macos";');
    assert.equal(platformInitializationScript('x"; alert(1); "'), 'window.__RIGHTKIT_PLATFORM__ = "unknown";');
  });
});

// Every fresh QA entry shares one ordinary detector, so the native-host case runs first.
describe("QA override options", () => {
  it("can let the native platform win inside a native host", async () => {
    browser(MAC);
    g.__TAURI_INTERNALS__ = {};
    g.__RIGHTKIT_QA_PLATFORM__ = "windows";
    nativeHost("macos");
    const { configurePlatform, getPlatform, loadPlatform } = await fresh("qa");
    configurePlatform({ nativeWinsOverQa: true });
    assert.equal(getPlatform(), "macos");
    await loadPlatform();
    assert.equal(getPlatform(), "macos");
  });

  it("keeps the override inside a native host by default", async () => {
    g.__TAURI_INTERNALS__ = {};
    g.__RIGHTKIT_QA_PLATFORM__ = "windows";
    nativeHost("macos");
    const { getPlatform, loadPlatform } = await fresh("qa");
    await loadPlatform();
    assert.equal(getPlatform(), "windows");
  });

  it("keeps the override outside a native host even when native is set to win", async () => {
    browser(MAC);
    g.__RIGHTKIT_QA_PLATFORM__ = "windows";
    const { configurePlatform, getPlatform } = await fresh("qa");
    configurePlatform({ nativeWinsOverQa: true });
    assert.equal(getPlatform(), "windows");
  });

  it("reads a custom query parameter, behind qa=1 unless configured otherwise", async () => {
    const gated = await fresh("qa");
    gated.configureQaPlatform({ qaQueryParam: "platformOverride" });
    assert.equal(gated.resolveQaPlatform({ query: "?qa=1&platformOverride=linux" }), "linux");
    assert.equal(gated.resolveQaPlatform({ query: "?qa=1&qaPlatform=linux" }), undefined);
    assert.equal(gated.resolveQaPlatform({ query: "?platformOverride=linux" }), undefined);
    const open = await fresh("qa");
    open.configureQaPlatform({ qaRequireQaFlag: false });
    assert.equal(open.resolveQaPlatform({ query: "?qaPlatform=mac" }), "macos");
    assert.equal(open.resolveQaPlatform({ query: "?other=win" }), undefined);
  });
});

// Static policy checks over an extension's manifest and sources: the rules that no browser test is needed to prove and
// that a careless edit could break without any type error. They read files; nothing is executed or loaded. The app gives
// the values it allows and registers each check with its test runner.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { initSync, signing_key_policy } from "../pkg/core.js";

export interface ExtensionPolicy {
  // The extension's folder: `manifest.json`, `src/` and the native host manifests are read from it.
  root: string;
  // The app's scripts in `src/`. `content.ts` among them is held to the content script rules.
  sources: readonly string[];
  // Modules of this package that run in the worker, the page and the popup.
  coreModules: readonly string[];
  permissions: readonly string[];
  extensionCsp: string;
  contentMatches: readonly string[];
  // Gesture mode pins no content_scripts and a single shared document-specific injection.
  // "capture": gesture fill, and one static script that only reports submitted logins.
  contentMode?: "gesture" | "capture";
  contentScript: string;
  serviceWorker: string;
  popupPage: string;
  nativeHost: { name: string; chromium: string; firefox?: string };
  // This package's compiled modules. Defaults to the ones beside this file.
  coreDist?: string;
}

export interface PolicyCheck {
  name: string;
  run: () => void;
}

const FORBIDDEN_KEYS = [
  "host_permissions", "optional_permissions", "optional_host_permissions", "externally_connectable", "web_accessible_resources",
  "sandbox", "omnibox", "devtools_page",
];

// Block comments, whole-line comments and trailing " // " comments removed, so prose cannot trip a code pattern.
export function codeOnly(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "")
    .replace(/[^\S\r\n\u2028\u2029]\/\/[^\S\r\n\u2028\u2029].*$/gm, "");
}

// The one relaxation a manifest may make: compiling the core's WebAssembly, as a script source.
const WASM_SOURCE = "'wasm-unsafe-eval'";

function withoutWasmSource(csp: string): string {
  return csp
    .split(";")
    .map((directive) => {
      const [name, ...values] = directive.trim().split(/\s+/);
      return [name, ...(name === "script-src" ? values.filter((value) => value !== WASM_SOURCE) : values)].join(" ");
    })
    .join("; ");
}

// What the source bans look for. Kept as text: these name what is refused, and use none of it.
const NETWORK = String.raw`\bfetch\s*\(|XMLHttpRequest|WebSocket|sendBeacon`;
const PERSISTENCE = String.raw`\.storage\b|localStorage|sessionStorage|indexedDB|caches\b|document\.cookie|\.cookies\b`;
const OTHER_STORAGE = String.raw`\.storage\b|localStorage|sessionStorage|caches\b|document\.cookie|\.cookies\b|indexedDB|crypto\.subtle`;

export function extensionPolicy(policy: ExtensionPolicy): PolicyCheck[] {
  const coreDist = policy.coreDist ?? fileURLToPath(new URL("..", import.meta.url));
  const read = (relative: string): string => readFileSync(join(policy.root, relative), "utf8");
  const manifest = (): Record<string, unknown> => JSON.parse(read("manifest.json")) as Record<string, unknown>;

  // What the source bans read: the app's scripts, and the core modules that ship.
  const shipped = (): [string, string][] => [
    ...policy.sources.map((name): [string, string] => [name, codeOnly(read(`src/${name}`))]),
    ...policy.coreModules.map((name): [string, string] => [`core ${name}`, codeOnly(readFileSync(join(coreDist, name), "utf8"))]),
  ];
  const banned = (pattern: RegExp, what: string): void => {
    for (const [name, text] of shipped()) assert.equal(pattern.test(text), false, `${name}: ${what}`);
  };

  return [
    {
      name: "manifest: MV3, no incognito, exactly these permissions and no host permissions",
      run: () => {
        const m = manifest();
        assert.equal(m.manifest_version, 3);
        assert.equal(m.incognito, "not_allowed");
        assert.deepEqual([...(m.permissions as string[])].sort(), [...policy.permissions].sort());
        for (const key of FORBIDDEN_KEYS) assert.equal(key in m, false, key);
        // The one shortcut allowed opens the popup, which is the toolbar button by another way.
        if ("commands" in m) assert.deepEqual(Object.keys(m.commands as object), ["_execute_action"]);
      },
    },
    {
      name: "manifest: strict extension CSP, no remote code",
      run: () => {
        const csp = (manifest().content_security_policy as Record<string, string>).extension_pages ?? "";
        assert.equal(csp, policy.extensionCsp);
        assert.equal(/unsafe-eval|unsafe-inline|https?:|\*/.test(withoutWasmSource(csp)), false);
      },
    },
    {
      name: "manifest: gesture only, or one static script in the isolated top frame",
      run: () => {
        const m = manifest();
        if (policy.contentMode === "gesture") {
          assert.equal("content_scripts" in m, false);
          assert.ok((m.permissions as string[]).includes("activeTab"));
          assert.ok((m.permissions as string[]).includes("scripting"));
          return;
        }
        if (policy.contentMode === "capture") {
          assert.ok((m.permissions as string[]).includes("activeTab"));
          assert.ok((m.permissions as string[]).includes("scripting"));
        }
        const scripts = m.content_scripts as Record<string, unknown>[];
        assert.equal(scripts.length, 1);
        const only = scripts[0] as Record<string, unknown>;
        assert.deepEqual(only.matches, policy.contentMatches);
        assert.equal(only.all_frames, false);
        assert.equal(only.match_about_blank, false);
        assert.equal(only.match_origin_as_fallback, false);
        assert.equal("world" in only, false); // the default is the isolated world; MAIN is never named
        assert.deepEqual(only.js, [policy.contentScript]);
        assert.equal("css" in only, false);
      },
    },
    {
      name: "manifest: the background is a module and the popup is the only page",
      run: () => {
        const m = manifest();
        const background = m.background as Record<string, unknown>;
        assert.equal(background.type, "module");
        assert.equal(background.service_worker, policy.serviceWorker);
        assert.equal((m.action as Record<string, unknown>).default_popup, policy.popupPage);
        assert.equal("options_ui" in m, false);
        assert.equal("chrome_url_overrides" in m, false);
      },
    },
    {
      name: "sources: no remote code, no dynamic code, no HTML injection",
      run: () => {
        banned(/\beval\s*\(/, "eval");
        banned(/new\s+Function\b/, "new Function");
        banned(/\bimportScripts\b/, "importScripts");
        banned(/\bimport\s*\(/, "dynamic import");
        banned(/\b(innerHTML|outerHTML|insertAdjacentHTML)\b|document\.write/, "html injection");
        banned(/https?:\/\//, "a URL");
        banned(/createElement\(\s*["']script["']/, "script element");
        banned(new RegExp(NETWORK), "network");
      },
    },
    {
      name: "sources: no persistence of any kind (no chrome.storage, no web storage, no IndexedDB, no cookies)",
      run: () => banned(new RegExp(PERSISTENCE), "persistence"),
    },
    {
      // The one thing an extension keeps: its pairing key, which the browser never hands to script, and the counter. The
      // core keeps it; signer.js only passes the calls on.
      name: "pairing key: kept by the core alone, and made so it cannot be exported",
      run: () => {
        const text = codeOnly(readFileSync(join(coreDist, "signer.js"), "utf8"));
        assert.equal(new RegExp(OTHER_STORAGE).test(text), false);
        assert.equal(/password|username|origin/.test(text), false, "signer.js keeps nothing");
        initSync({ module: readFileSync(join(coreDist, "pkg", "core_bg.wasm")) });
        assert.deepEqual(signing_key_policy(), { extractable: false, usages: ["sign"] });
      },
    },
    {
      name: "sources: nothing injects into the page's own world",
      run: () => {
        banned(/registerContentScripts|world\s*:/, "page world");
        // App scripts and every other shared module must leave the browser injection API alone.
        for (const [name, text] of shipped()) {
          if (name === "core background.js" && policy.coreModules.includes("background.js")) {
            const compact = text.replace(/\s+/g, " ");
            const exact = 'api.scripting.executeScript({ target: { tabId, documentIds: [documentId] }, files: [script], })';
            if (compact.includes("executeScript")) {
              assert.equal(compact.split(exact).length, 2, "one packaged-file call targeting the exact document");
              assert.equal(/executeScript|\.scripting\b/.test(compact.replace(exact, "").replace("if (!api.scripting)", "")), false);
            } else if (policy.contentMode !== undefined) {
              assert.fail("the gesture controller is absent from the shipped core");
            }
          } else {
            assert.equal(/executeScript|\.scripting\b/.test(text), false, `${name}: unexpected injection API`);
          }
        }
      },
    },
    {
      name: "content script: a classic script, with no imports and no exports",
      run: () => assert.equal(/^\s*(import|export)\b/m.test(codeOnly(read("src/content.ts"))), false),
    },
    {
      // The top-frame and https guard and the fill, write and capture rules are the page agent and its own tests. This
      // proves that the content script starts it and does nothing to the page or the background beside it.
      name: "content script: it only starts the core's page agent, with the runtime and the banner",
      run: () => {
        const text = codeOnly(read("src/content.ts"));
        if (policy.contentMode === "gesture") {
          assert.deepEqual([...text.matchAll(/pageRules\.(\w+)/g)].map((match) => match[1]), [
            "extensionApi", "startPageAgent",
          ]);
          assert.match(text, /pageRules\.startPageAgent\(\{ runtime: api\.runtime, showBanner: \(\) => \{\}, capture: false \}\);/);
          assert.equal(/onMessage|sendMessage|addEventListener|querySelector|elementFromPoint|document\.forms|\.value\b/.test(text), false);
          return;
        }
        if (policy.contentMode === "capture") {
          assert.deepEqual([...text.matchAll(/pageRules\.(\w+)/g)].map((match) => match[1]), ["extensionApi", "startPageAgent"]);
          assert.match(text, /pageRules\.startPageAgent\(\{ runtime: api\.runtime, showBanner: \(\) => \{\} \}\);/);
          assert.equal(/onMessage|sendMessage|addEventListener|querySelector|elementFromPoint|document\.forms|\.value\b/.test(text), false);
          return;
        }
        const used = [...text.matchAll(/pageRules\.(\w+)/g)].map((match) => match[1] ?? "");
        assert.deepEqual(used.filter((name) => name !== "pageNotice" && name !== "extensionApi"), ["startPageAgent"]);
        assert.match(text, /pageRules\.startPageAgent\(\{ runtime: api\.runtime, showBanner \}\);/);
        assert.equal(/onMessage|sendMessage|addEventListener|querySelector|elementFromPoint|document\.forms|\.value\b/.test(text), false);
      },
    },
    {
      name: "native host manifests: each shipped browser family uses only its own extension",
      run: () => {
        const m = manifest();
        const chromium = JSON.parse(read(policy.nativeHost.chromium)) as Record<string, unknown>;
        assert.equal(chromium.name, policy.nativeHost.name);
        assert.match(String(chromium.path), /^__ABSOLUTE_PATH_TO_/);
        // Chromium names an extension by the first 16 bytes of the SHA-256 of its public key, written with the letters a to p.
        assert.ok(Buffer.from(String(m.key ?? ""), "base64").length > 0, "the manifest holds no public key");
        const digest = createHash("sha256").update(Buffer.from(String(m.key), "base64")).digest("hex");
        const id = [...digest.slice(0, 32)].map((c) => String.fromCharCode(97 + Number.parseInt(c, 16))).join("");
        assert.deepEqual(chromium.allowed_origins, [`chrome-extension://${id}/`]);
        assert.equal("allowed_extensions" in chromium, false);
        if (policy.nativeHost.firefox === undefined) {
          assert.notEqual(policy.contentMode, undefined);
          assert.equal("browser_specific_settings" in m, false);
          assert.equal("scripts" in (m.background as Record<string, unknown>), false);
          return;
        }
        const firefox = JSON.parse(read(policy.nativeHost.firefox)) as Record<string, unknown>;
        const gecko = (m.browser_specific_settings as { gecko: { id: string } }).gecko;
        assert.ok(gecko.id, "the manifest names no Firefox id");
        assert.equal(firefox.name, policy.nativeHost.name);
        assert.match(String(firefox.path), /^__ABSOLUTE_PATH_TO_/);
        assert.deepEqual(firefox.allowed_extensions, [gecko.id]);
        assert.equal("allowed_origins" in firefox, false);
      },
    },
  ];
}

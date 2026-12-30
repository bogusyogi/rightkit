// The build step of an extension over this package: the page rules inlined ahead of the content script, the vendored
// modules, the refusals, the built-folder check and the source policy. Runs on the compiled modules beside this test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Script } from "node:vm";
import { assertClassicScript, buildExtension, CORE_WASM, checkExtensionDist, pageRulesSource, VENDOR_DIR } from "./build/build.js";
import { codeOnly, extensionPolicy, type ExtensionPolicy } from "./build/policy.js";

const COMPILED = fileURLToPath(new URL(".", import.meta.url));

// A stand-in for the core's compiled page.js: the rules and the page agent, each an export function or const.
const CORE_PAGE_JS = [
  'export const PAGE_MESSAGES = { lock: "vault:lock" };',
  "export function startPageAgent(options) {}",
  "export function pageNotice(options) { return () => {}; }",
  "export function extensionApi() { return globalThis.browser ?? globalThis.chrome; }",
  "",
].join("\n");

test("build: the core's page rules go ahead of content.js as one const, with the export keywords stripped", () => {
  const rules = pageRulesSource(CORE_PAGE_JS);
  assert.match(rules, /^const pageRules = \(\(\) => \{/);
  assert.match(rules, /return \{ startPageAgent, pageNotice, extensionApi \};/);
  assert.match(rules, /^function pageNotice\(options\)/m);
  assert.equal(/^\s*export\b/m.test(rules), false);
  // Parsed as a classic script: an import or an export anywhere in it would be a syntax error here.
  new Script(`${rules}\nconst compiledContent = 1;`, { filename: "content.js" });
  assertClassicScript(`${rules}(() => {\n  "use strict";\n})();\n`, "content.js");
  // The module that ships passes the same way.
  new Script(pageRulesSource(readFileSync(join(COMPILED, "page.js"), "utf8")), { filename: "content.js" });
});

test("build: an import in the core's page rules is refused", () => {
  for (const bad of [
    'import { x } from "./other.js";',
    'export * from "./other.js";',
    'const late = await import("./other.js");',
    "console.log(import.meta.url);",
  ]) {
    assert.throws(() => pageRulesSource(`${bad}\n${CORE_PAGE_JS}`), /imports at run time|exports something other than a function or a const/, bad);
  }
});

test("build: an export other than export function or export const is refused, and so is a missing rule", () => {
  assert.throws(() => pageRulesSource(`${CORE_PAGE_JS}\nexport default 1;`), /exports something other than/);
  assert.throws(() => pageRulesSource(`${CORE_PAGE_JS}\nexport { originOf };`), /exports something other than/);
  assert.throws(() => pageRulesSource(`${CORE_PAGE_JS}\nexport class Extra {}`), /exports something other than/);
  assert.throws(() => pageRulesSource(CORE_PAGE_JS.replace("export function extensionApi", "export function other")), /does not define extensionApi/);
  assert.throws(() => pageRulesSource(CORE_PAGE_JS.replace("export function startPageAgent", "export function other")), /does not define startPageAgent/);
});

test("build: a content script that is not classic is refused", () => {
  assert.throws(() => assertClassicScript('import x from "y";\n(() => {})();\n', "content.js"), /must not contain import or export/);
  assert.throws(() => assertClassicScript("export const a = 1;\n", "content.js"), /must not contain import or export/);
  assertClassicScript('(() => {\n  "use strict";\n})();\n', "content.js");
});

const MANIFEST = {
  manifest_version: 3,
  incognito: "not_allowed",
  permissions: ["alarms"],
  key: "c3ludGhldGlj",
  background: { service_worker: "background.js", type: "module" },
  content_scripts: [{ matches: ["https://*/*"], js: ["content.js"], all_frames: false, match_about_blank: false, match_origin_as_fallback: false }],
  action: { default_popup: "popup.html" },
  content_security_policy: { extension_pages: "default-src 'none'" },
  browser_specific_settings: { gecko: { id: "synthetic@example.test" } },
};

// An extension folder as the app's compile leaves it.
function extension(): string {
  const root = mkdtempSync(join(tmpdir(), "extension-"));
  mkdirSync(join(root, "dist"));
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "manifest.json"), JSON.stringify(MANIFEST));
  writeFileSync(join(root, "src", "popup.html"), '<script src="popup.js" type="module"></script>\n');
  writeFileSync(join(root, "dist", "background.js"), 'import { startBackground } from "@rightkit/vault-extension-core";\n');
  writeFileSync(join(root, "dist", "popup.js"), "import { startPopup } from '@rightkit/vault-extension-core';\n");
  writeFileSync(join(root, "dist", "content.js"), "(() => {})();\n");
  return root;
}

const BUILD = { assets: ["manifest.json", "src/popup.html"], modules: ["background.js", "popup.js"], contentScript: "content.js", files: ["popup.js"], coreDist: COMPILED };
const DIST = { serviceWorker: "background.js", popupPage: "popup.html" };

test("build: the folder loads, names no bare package and is built once", () => {
  const root = extension();
  try {
    buildExtension({ root, ...BUILD });
    const dist = join(root, "dist");
    for (const module of BUILD.modules) assert.equal(readFileSync(join(dist, module), "utf8").includes(`"./${VENDOR_DIR}/index.js"`), true, module);
    assert.match(readFileSync(join(dist, "content.js"), "utf8"), /^const pageRules = [\s\S]*\(\(\) => \{\}\)\(\);\n$/);
    checkExtensionDist(dist, DIST);
    assert.throws(() => buildExtension({ root, ...BUILD }), /already holds pageRules/);
    assert.throws(() => buildExtension({ root, ...BUILD, files: ["popup.css"] }), /dist is missing: popup\.css/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("build: a content script that is not a classic script is refused", () => {
  const root = extension();
  try {
    writeFileSync(join(root, "dist", "content.js"), 'import x from "y";\n(() => {})();\n');
    assert.throws(() => buildExtension({ root, ...BUILD }), /must not contain import or export/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("build: a built folder with inline script, a remote URL or code from a string is refused", () => {
  const root = extension();
  try {
    buildExtension({ root, ...BUILD });
    const dist = join(root, "dist");
    for (const [file, text, refusal] of [
      ["popup.html", "<script>run()</script>", /inline script/],
      ["popup.html", '<a href="https://example.test">x</a>', /remote URL/],
      ["popup.js", "eval(x)", /dynamic code/],
      ["popup.js", "new Function(x)", /dynamic code/],
    ] as const) {
      const before = readFileSync(join(dist, file), "utf8");
      writeFileSync(join(dist, file), text);
      assert.throws(() => checkExtensionDist(dist, DIST), refusal);
      writeFileSync(join(dist, file), before);
    }
    assert.throws(() => checkExtensionDist(dist, { ...DIST, serviceWorker: "other.js" }), /unexpected manifest/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("policy: the allowed manifest and sources pass, and each banned thing is refused", () => {
  const root = extension();
  try {
    writeFileSync(join(root, "src", "content.ts"), "const showBanner = pageRules.pageNotice({ text: T, style: {} });\npageRules.startPageAgent({ runtime: api.runtime, showBanner });\n");
    const policy: ExtensionPolicy = {
      root,
      sources: ["content.ts"],
      coreModules: ["background.js", "page.js", "wire.js", "popup.js"],
      permissions: ["alarms"],
      extensionCsp: "default-src 'none'",
      contentMatches: ["https://*/*"],
      contentScript: "content.js",
      serviceWorker: "background.js",
      popupPage: "popup.html",
      nativeHost: { name: "test.host", chromium: "chromium.json", firefox: "firefox.json" },
      coreDist: COMPILED,
    };
    const run = (name: string) => extensionPolicy(policy).find((check) => check.name.startsWith(name))?.run();
    // Everything but the native host manifests, which this folder does not hold.
    for (const check of extensionPolicy(policy)) if (!check.name.startsWith("native host")) check.run();
    writeFileSync(join(root, "src", "content.ts"), "localStorage.x = fetch(y);\n");
    assert.throws(() => run("sources: no remote code"), /network/);
    assert.throws(() => run("sources: no persistence"), /persistence/);
    assert.throws(() => run("content script: it only starts"));
    writeFileSync(join(root, "manifest.json"), JSON.stringify({ ...MANIFEST, host_permissions: [] }));
    assert.throws(() => run("manifest: MV3"), /host_permissions/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("build: a trailing comment hides only its own line from the source bans", () => {
  for (const hidden of ["let a = 1; //\nfetch(1);\n", "let a = 1; // prose\nfetch(1);\n", "let a = 1; //\u2028fetch(1);\n"]) assert.match(codeOnly(hidden), /fetch\(1\)/);
  assert.doesNotMatch(codeOnly("let a = 1; // fetch(1)\n"), /fetch/);
});

test("build: gesture manifest checks the packaged script and repeat evaluation does not redeclare pageRules", () => {
  const root = extension();
  try {
    const { content_scripts: _static, ...gesture } = MANIFEST;
    writeFileSync(join(root, "manifest.json"), JSON.stringify(gesture));
    buildExtension({ root, ...BUILD });
    const dist = join(root, "dist");
    const compiled = readFileSync(join(dist, "content.js"), "utf8");
    const twice = new Script(`${compiled}\n${compiled}`);
    twice.runInNewContext();
    checkExtensionDist(dist, { ...DIST, gestureContentScript: "content.js" });
    writeFileSync(join(dist, "manifest.json"), JSON.stringify(MANIFEST));
    assert.throws(() => checkExtensionDist(dist, { ...DIST, gestureContentScript: "content.js" }), /must not auto-inject/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("policy: the CSP may name 'wasm-unsafe-eval' as a script source, and nothing else is relaxed", () => {
  const root = extension();
  try {
    const run = (csp: string) => {
      writeFileSync(join(root, "manifest.json"), JSON.stringify({ ...MANIFEST, content_security_policy: { extension_pages: csp } }));
      extensionPolicy({ root, extensionCsp: csp, coreDist: COMPILED } as ExtensionPolicy)
        .find((check) => check.name.startsWith("manifest: strict extension CSP"))?.run();
    };
    run("default-src 'none'; script-src 'self' 'wasm-unsafe-eval'");
    for (const bad of [
      "script-src 'self' 'unsafe-eval'",
      "script-src 'self' 'wasm-unsafe-eval' 'unsafe-inline'",
      "default-src 'wasm-unsafe-eval'",
      "script-src 'self' https://cdn.example",
    ]) {
      assert.throws(() => run(bad), bad);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("build: the core's WebAssembly is vendored beside its modules, and the signing key check holds", () => {
  const root = extension();
  try {
    buildExtension({ root, ...BUILD });
    for (const file of CORE_WASM) assert.ok(existsSync(join(root, "dist", VENDOR_DIR, file)), file);
    extensionPolicy({ root, coreDist: COMPILED } as ExtensionPolicy).find((check) => check.name.startsWith("pairing key"))?.run();
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

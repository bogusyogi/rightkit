// Turns the compiled output of an extension that uses this package into a loadable folder, and checks it. It runs in Node
// after the app's own compile: it vendors this package beside the scripts (a browser cannot resolve a bare package name),
// puts the page rules ahead of the content script, and refuses a folder that would not load. The app names its files.
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

export const CORE_PACKAGE = "@rightkit/vault-extension-core";
export const VENDOR_DIR = "vendor/rightkit-vault-extension-core";
// What page.js exports for a content script, which reaches them through `pageRules`.
export const PAGE_RULE_NAMES = ["startPageAgent", "pageNotice", "extensionApi"] as const;
// The core compiled to WebAssembly and its JavaScript glue, vendored beside the scripts.
export const CORE_WASM = ["pkg/core.js", "pkg/core_bg.wasm"] as const;

// The page rules as one classic-script const. page.js is an ES module of plain declarations: no import anywhere, and every
// export a function or a const, whose export keyword is stripped here.
export function pageRulesSource(pageJs: string): string {
  if (/^[ \t]*import\b|\bimport\s*\(|\bimport\.meta\b/m.test(pageJs)) {
    throw new Error("the core's page.js imports at run time; the page rules must be self-contained");
  }
  for (const line of pageJs.match(/^[ \t]*export\b.*$/gm) ?? []) {
    if (!/^export (function|const) /.test(line)) {
      throw new Error("the core's page.js exports something other than a function or a const");
    }
  }
  const body = pageJs.replace(/^export (?=function |const )/gm, "");
  for (const name of PAGE_RULE_NAMES) {
    if (!new RegExp(`^(function|const) ${name}\\b`, "m").test(body)) {
      throw new Error(`the core's page.js does not define ${name}`);
    }
  }
  return `const pageRules = (() => {\n"use strict";\n${body}\nreturn { ${PAGE_RULE_NAMES.join(", ")} };\n})();\n`;
}

// A content script is a classic script: an import or an export would stop it loading.
export function assertClassicScript(text: string, file: string): void {
  if (/^\s*(import|export)\s/m.test(text)) {
    throw new Error(`${file} is a content script and must not contain import or export`);
  }
}

export interface BuildExtensionOptions {
  // The content script is also injected on demand, so it is wrapped even when the manifest names it.
  alsoInjected?: boolean;
  // The extension's folder. The compiled scripts are already in its `dist/`.
  root: string;
  // Files copied into `dist/` under their own names, relative to `root`, the manifest among them.
  assets: readonly string[];
  // Compiled scripts that import this package by name.
  modules: readonly string[];
  // The compiled content script the page rules go ahead of.
  contentScript: string;
  // Files that must be in `dist/` besides those the manifest names.
  files: readonly string[];
  // This package's compiled modules. Defaults to the ones beside this file.
  coreDist?: string;
}

interface Manifest {
  background: { service_worker: string; scripts?: string[] };
  content_scripts?: { js: string[] }[];
  action: { default_popup: string };
}

const ownDist = (): string => fileURLToPath(new URL("..", import.meta.url));

export function buildExtension(options: BuildExtensionOptions): void {
  const { root, coreDist = ownDist() } = options;
  const dist = join(root, "dist");
  for (const asset of options.assets) copyFileSync(join(root, asset), join(dist, basename(asset)));

  // This package's built files (plain ES modules, no runtime dependency) go beside the scripts, under the same names.
  const vendor = join(dist, VENDOR_DIR);
  mkdirSync(vendor, { recursive: true });
  const coreFiles = readdirSync(coreDist).filter((file) => file.endsWith(".js") && !file.endsWith(".test.js"));
  if (!coreFiles.includes("index.js")) throw new Error(`${CORE_PACKAGE} has no built index.js in ${coreDist}`);
  for (const file of coreFiles) copyFileSync(join(coreDist, file), join(vendor, file));
  mkdirSync(join(vendor, "pkg"), { recursive: true });
  for (const file of CORE_WASM) {
    if (!existsSync(join(coreDist, file))) throw new Error(`${CORE_PACKAGE} has no built ${file} in ${coreDist}`);
    copyFileSync(join(coreDist, file), join(vendor, file));
  }

  // The package name becomes the vendored entry point.
  const bareImport = new RegExp(`(["'])${CORE_PACKAGE.replace(/[/@]/g, (c) => `\\${c}`)}\\1`, "g");
  for (const module of options.modules) {
    const path = join(dist, module);
    const text = readFileSync(path, "utf8").replace(bareImport, `"./${VENDOR_DIR}/index.js"`);
    writeFileSync(path, text);
    if (/from\s+["']@/.test(text)) throw new Error(`${module} still names a bare package; a browser cannot load it`);
  }

  const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as Manifest;
  const referenced = [
    manifest.background.service_worker,
    ...(manifest.background.scripts ?? []),
    ...(manifest.content_scripts ?? []).flatMap((entry) => entry.js),
    options.contentScript,
    manifest.action.default_popup,
    ...options.files,
    `${VENDOR_DIR}/index.js`,
    ...CORE_WASM.map((file) => `${VENDOR_DIR}/${file}`),
  ];
  const missing = referenced.filter((file) => !existsSync(join(dist, file)));
  if (missing.length > 0) throw new Error(`dist is missing: ${missing.join(", ")}`);

  // The page rules go ahead of the compiled content script, as one const, before the classic-script check below.
  const pagePath = join(coreDist, "page.js");
  if (!existsSync(pagePath)) throw new Error(`${CORE_PACKAGE} has no built page.js in ${coreDist}`);
  const contentPath = join(dist, options.contentScript);
  const compiled = readFileSync(contentPath, "utf8");
  if (compiled.includes("const pageRules")) throw new Error(`${options.contentScript} already holds pageRules`);
  const bundled = pageRulesSource(readFileSync(pagePath, "utf8")) + compiled;
  // A script that is also injected on demand has to keep its lexical scope to itself, static or not.
  if (manifest.content_scripts === undefined || options.alsoInjected) {
    // Keep the entire classic bundle lexical scope local for repeat on-demand execution in this document.
    writeFileSync(contentPath, `(() => {\n${bundled}\n})();\n`);
    assertClassicScript(readFileSync(contentPath, "utf8"), options.contentScript);
  } else {
    writeFileSync(contentPath, bundled);
  }

  for (const entry of manifest.content_scripts ?? []) {
    for (const file of entry.js) assertClassicScript(readFileSync(join(dist, file), "utf8"), file);
  }
}

export interface DistExpectation {
  serviceWorker: string;
  popupPage: string;
  // When declared, this file is injected only on calling its bundled gesture controller.
  gestureContentScript?: string;
  // With the gesture script, the one static script: it reports submitted logins, on https pages, in the top frame.
  captureContentScript?: string;
}

// The built extension: the manifest names what the app expects, those files are there, and nothing is inline, remote or
// run from a string.
export function checkExtensionDist(dist: string, expected: DistExpectation): void {
  const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as Partial<Manifest>;
  if (manifest.background?.service_worker !== expected.serviceWorker || manifest.action?.default_popup !== expected.popupPage) {
    throw new Error("unexpected manifest");
  }
  if (!existsSync(join(dist, expected.serviceWorker)) || !existsSync(join(dist, expected.popupPage))) {
    throw new Error("a file the manifest names is missing");
  }
  if (expected.gestureContentScript !== undefined) {
    const scripts = manifest.content_scripts;
    if (expected.captureContentScript === undefined) {
      if (scripts !== undefined) throw new Error("gesture manifest must not auto-inject");
    } else if (scripts?.length !== 1 || scripts[0]?.js.join() !== expected.captureContentScript) {
      throw new Error("the manifest must inject only the capture script");
    }
    assertClassicScript(readFileSync(join(dist, expected.gestureContentScript), "utf8"), expected.gestureContentScript);
  }
  const page = readFileSync(join(dist, expected.popupPage), "utf8");
  if (/<script[^>]*>[^<\r\n]/.test(page)) throw new Error(`inline script in ${expected.popupPage}`);
  if (/(src|href)="https?:\/\//.test(page)) throw new Error(`remote URL in ${expected.popupPage}`);
  for (const file of readdirSync(dist).filter((name) => name.endsWith(".js"))) {
    if (/\beval\(|new Function/.test(readFileSync(join(dist, file), "utf8"))) throw new Error(`dynamic code in the build: ${file}`);
  }
}

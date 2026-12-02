import { createHash } from "node:crypto";
import { closeSync, existsSync, lstatSync, openSync, readFileSync, readSync, readdirSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { featuresInTokens, resolveCargoManifestPath, scriptTarget, tokenize } from "./qa-build-features.mjs";
import { isNativeBinaryHeader } from "./qa-control-scan.mjs";
import { CONTROL_CRATE, OWNER_SESSION_NAMES, controlServiceLockFindings, loadControlPin, ownerSessionHits, owningCrateName, pinnedControlEntry } from "./control-service.mjs";
import { buildScriptRefs, cfgPredicateOf, rustCfgGatedRanges, rustFileGates, cfgImplies, swiftConditionEnclosed } from "./release-switch-cfg.mjs";
import { nodeHostTriple } from "./stage-sidecar-command.mjs";
import { WIN_PACKAGE_DEFAULT_TRIPLE } from "./win-package-recipe.mjs";

export const TEST_MODE_MARKER = "RIGHTKIT-TEST-MODE-COMPILED";
const CHUNK = 4 * 1024 * 1024;
const FORBIDDEN_CLASSES = new Set(["S1", "S2", "S3", "S4"]);
const CLASSES = new Set(["S1", "S2", "S3", "S4", "S5", "S6", "S7"]);
const ANCHOR = /^[^:\s][^:]*:[1-9][0-9]*$/;
const HANDOFF_SET = /(?:\.envs?\s*\(|\bset_var\s*\(|\bsetenv\s*\(|\benvironment\s*\[|\benv\w*\s*\.\s*insert\s*\()/;
const HANDOFF_CLEAR = /(?:\benv_remove\s*\(|\bremove_var\s*\(|\bunsetenv\s*\(|\bremoveValue\s*\()/;
const CHANNELS = new Set(["env", "argv", "settings", "preference", "frontend"]);
const COMPILED_OUT = /^(feature:[A-Za-z0-9_-]+|cfg:test|cfg:debug_assertions|swift:[A-Za-z_][A-Za-z0-9_]*)$/;
const SWIFT_COMPILED_OUT = /^swift:([A-Za-z_][A-Za-z0-9_]*)$/;
const PRESENCE_MECHANISMS = new Set(["scrub", "clear", "set"]);
const PRESENCE_OWNERS = new Set(["crate", "app"]);
const BUILD_CONSTANT_CHANNELS = new Set(["option_env", "env", "vite-define"]);

export const REGISTRY = JSON.parse(readFileSync(new URL("./release-switch-registry.json", import.meta.url), "utf8"));
REGISTRY.denyNames = [...REGISTRY.denyNames, ...[REGISTRY.webQa.define, ...REGISTRY.webQa.retired].map((name) => ({ name, class: "S1" }))];
const OS_PROVIDED = new Set(REGISTRY.osProvided);
const OWNER_SESSION_SET = new Set(OWNER_SESSION_NAMES);

const FEATURE_LINE = /^[\s│├└─|`+\\-]*([A-Za-z0-9_][A-Za-z0-9_-]*)(?: v[^\s]+)? feature "([^"]+)"/;

export function featureClosureFindings(treeText, { forbidden = [...REGISTRY.forbiddenFeatures, ...REGISTRY.conditionalForbiddenFeatures["content-only"]], allowDevtools = false } = {}) {
  const deny = new Set(forbidden);
  const findings = []; const seen = new Set();
  for (const line of String(treeText).split(/\r?\n/)) {
    const m = FEATURE_LINE.exec(line);
    if (!m || (!deny.has(m[2]) && !deny.has(`${m[1]}/${m[2]}`))) continue;
    if (allowDevtools && REGISTRY.conditionalForbiddenFeatures["content-only"].includes(m[2])) continue;
    const id = `forbidden-feature ${m[2]}`;
    const key = `${m[1]}/${m[2]}`;
    if (seen.has(key)) continue;
    seen.add(key);
    findings.push({ layer: "feature-closure", rule: id, file: `<cargo tree>`, reason: `${id}: crate \`${m[1]}\` has feature \`${m[2]}\` enabled in the resolved graph` });
  }
  return findings;
}

export const REMOTE_SERVICE_CRATE = "rightkit-daemon-remote";
export const REMOTE_SERVICE_FEATURE = "remote";
export const REMOTE_LOOPBACK_CRATE = "rightkit-daemon";
export const REMOTE_LOOPBACK_FEATURE = "remote-loopback";

const TREE_PREFIX = /^[\s│├└─|`+\\-]*/;
function featureTreeEntries(treeText) {
  const entries = []; const stack = [];
  for (const line of String(treeText).split(/\r?\n/)) {
    if (!line.trim()) continue;
    const depth = Math.floor(TREE_PREFIX.exec(line)[0].length / 4);
    const m = FEATURE_LINE.exec(line);
    const entry = { crate: m ? m[1] : null, feature: m ? m[2] : null, parent: depth > 0 ? (stack[depth - 1] ?? null) : null };
    stack[depth] = entry; stack.length = depth + 1;
    if (m) entries.push(entry);
  }
  return entries;
}
const impliedByLoopback = (entry) => entry.parent?.crate === REMOTE_LOOPBACK_CRATE && entry.parent?.feature === REMOTE_LOOPBACK_FEATURE;

export function remoteServiceFindings(treeText, { remoteHost = false } = {}) {
  if (typeof remoteHost !== "boolean") throw new Error(`releaseSwitches.remoteHost must be true or false, got ${JSON.stringify(remoteHost)}`);
  if (remoteHost) return [];
  const findings = []; const seen = new Set();
  for (const entry of featureTreeEntries(treeText)) {
    if (entry.crate !== REMOTE_SERVICE_CRATE || entry.feature !== REMOTE_SERVICE_FEATURE || seen.has(entry.crate) || impliedByLoopback(entry)) continue;
    seen.add(entry.crate);
    const id = "remote-feature-undeclared";
    findings.push({ layer: "feature-closure", rule: id, file: "<cargo tree>", reason: `${id}: crate \`${REMOTE_SERVICE_CRATE}\` has feature \`${REMOTE_SERVICE_FEATURE}\` enabled in the resolved graph, but the app does not declare releaseSwitches.remoteHost: true (only Pulse and PostRight server builds may enable it)` });
  }
  return findings;
}

export function remoteLoopbackFindings(treeText, { remoteLoopback = false } = {}) {
  if (typeof remoteLoopback !== "boolean") throw new Error(`releaseSwitches.remoteLoopback must be true or false, got ${JSON.stringify(remoteLoopback)}`);
  if (remoteLoopback) return [];
  for (const entry of featureTreeEntries(treeText)) {
    if (entry.crate !== REMOTE_LOOPBACK_CRATE || entry.feature !== REMOTE_LOOPBACK_FEATURE) continue;
    const id = "remote-loopback-undeclared";
    return [{ layer: "feature-closure", rule: id, file: "<cargo tree>", reason: `${id}: crate \`${REMOTE_LOOPBACK_CRATE}\` has feature \`${REMOTE_LOOPBACK_FEATURE}\` enabled in the resolved graph, but the app does not declare releaseSwitches.remoteLoopback: true (only a headless engine build that serves its own loopback API may enable it; releaseSwitches.remoteHost does not cover it)` }];
  }
  return [];
}

export function commandTokens(command) {
  const parts = typeof command === "string" ? [command] : [command?.cmd, ...(command?.args ?? [])].filter((v) => v !== undefined).map(String);
  return [...parts, ...parts.flatMap((p) => tokenize(p))];
}

function readPackageScripts(root) {
  try { return JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")).scripts ?? {}; } catch { return {}; }
}

export function resolveFeatureClosure(options = {}) {
  return resolveCargoTree(options);
}

const MAC_SLICES = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
const UPDATER_PLATFORM_TRIPLES = {
  "darwin-aarch64": ["mac", "aarch64-apple-darwin"],
  "darwin-x86_64": ["mac", "x86_64-apple-darwin"],
  "windows-x86_64": ["win", "x86_64-pc-windows-msvc"],
  "windows-aarch64": ["win", "aarch64-pc-windows-msvc"],
};
const PLATFORM_HOST_OS = { win: "windows", mac: "apple-darwin" };

export function shippedRustTriples({ platform, target, hostTriple = nodeHostTriple } = {}) {
  const explicit = target?.cargoTarget ?? target?.targetTriple ?? target?.rustTarget;
  if (explicit) return explicit === "universal-apple-darwin" ? [...MAC_SLICES] : [explicit];
  if (target?.winPackage) return [target.winPackage.triple ?? WIN_PACKAGE_DEFAULT_TRIPLE];
  if (target?.macPackage) {
    const spec = target.macPackage;
    if (spec.triple) return spec.triple === "universal-apple-darwin" ? [...MAC_SLICES] : [spec.triple];
    if (spec.universal === false) return [hostTriple()];
    return [...MAC_SLICES];
  }
  if (platform === "ios") return ["aarch64-apple-ios"];
  if (platform === "win" || platform === "mac") {
    const fromUpdater = [...new Set((target?.updater?.artifacts ?? [])
      .map((artifact) => UPDATER_PLATFORM_TRIPLES[artifact?.platform])
      .filter((entry) => entry && entry[0] === platform)
      .map((entry) => entry[1]))];
    if (fromUpdater.length) return fromUpdater;
    const host = hostTriple();
    if (host.includes(PLATFORM_HOST_OS[platform])) return [host];
  }
  throw new Error(`release-switch-target-unknown: cannot name the Rust triple(s) the ${platform} release ships; declare targets.${platform}.cargoTarget`);
}

export function resolveCargoTree({ root, manifest, cargoManifest, rust, features = [], scripts, triple, triples, commandTexts = [],
  edges = "features,no-dev", prefix, noDefaultFeatures = false, label = "feature closure", run = spawnSync } = {}) {
  const { rel, declared, candidates } = resolveCargoManifestPath({ root, cargoManifest, manifest });
  if (!rel) {
    if (rust === false) return { skipped: "releaseSwitches.rust is false: the app declares no Rust" };
    throw new Error(`release-switch-manifest-missing: no Cargo manifest found for ${root} (tried ${candidates.join(", ")}${declared.length ? `; declared: ${declared.join(", ")}` : ""}). A Rust app must resolve its manifest via targets.<os>.cargoManifest or releaseSwitches.manifest; an app with no Rust must set releaseSwitches.rust: false.`);
  }
  if (declared.length && !declared.some((c) => existsSync(path.join(root, c)))) {
    throw new Error(`release-switch-manifest-missing: declared manifest ${declared.join(", ")} does not exist under ${root}`);
  }
  const baseArgs = ["tree", "--color", "never", "-e", edges, "--locked", "--manifest-path", path.join(root, rel)];
  if (prefix) baseArgs.push("--prefix", prefix);
  const tripleList = [...new Set((typeof triples === "function" ? triples() : triples) ?? (triple ? [triple] : []))];
  if (tripleList.length === 0) throw new Error(`${label}: no Rust target triple given; the closure never runs \`cargo tree --target all\` (the build broker refuses it). Declare targets.<os>.cargoTarget`);
  const pkgScripts = scripts ?? readPackageScripts(root);
  const combos = new Map();
  const comboFor = (text) => {
    const expanded = [];
    const expand = (t, depth, seen) => {
      expanded.push(t);
      const script = scriptTarget(commandTokens(t));
      if (script && depth < 3 && Object.hasOwn(pkgScripts, script) && !seen.has(script)) expand(String(pkgScripts[script]), depth + 1, new Set([...seen, script]));
    };
    expand(text, 0, new Set());
    let noDefault = noDefaultFeatures;
    let allFeatures = false;
    const enabled = [...features];
    for (const t of expanded) {
      const tokens = commandTokens(t);
      if (tokens.includes("--no-default-features")) noDefault = true;
      if (tokens.includes("--all-features")) allFeatures = true;
      enabled.push(...featuresInTokens(tokens).enabled);
    }
    const list = [...new Set(enabled)].sort();
    combos.set(`${rel}|${noDefault}|${allFeatures}|${list.join(",")}`, { noDefault, allFeatures, list });
  };
  const texts = commandTexts.filter(Boolean);
  if (texts.length === 0) comboFor("");
  for (const text of texts) comboFor(text);
  const trees = [];
  for (const { noDefault, allFeatures, list } of combos.values()) {
    for (const tripleArg of tripleList) {
    const args = [...baseArgs, "--target", tripleArg];
    if (noDefault) args.push("--no-default-features");
    if (allFeatures) args.push("--all-features");
    if (list.length) args.push("--features", list.join(","));
    const result = run("cargo", args, { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
    if (result.error || result.status !== 0) {
      throw new Error(`${label}: \`cargo ${args.join(" ")}\` failed (${result.error?.message ?? `exit ${result.status}`}): ${String(result.stderr ?? "").trim().slice(0, 600)}. The resolved feature graph is the authoritative test-mode check, so a release cannot continue without it.`);
    }
    const out = String(result.stdout ?? "");
    if (!out.trim()) throw new Error(`${label}: \`cargo tree\` printed nothing; cannot verify`);
    trees.push(out);
    }
  }
  const treeText = trees.join("\n");
  return { treeText, trees, manifest: rel };
}

export function inventoryDenyNames(inventoryText) {
  const { doc } = parseInventory(inventoryText);
  return (doc?.switches ?? []).filter((e) => FORBIDDEN_CLASSES.has(e?.class) && typeof e?.name === "string" && e.name).map((e) => ({ name: e.name, class: e.class }));
}

export function commandSwitchFindings(argv, { forbidden = [...REGISTRY.forbiddenFeatures, ...REGISTRY.conditionalForbiddenFeatures["content-only"]], allowDevtools = false } = {}) {
  const deny = new Set(forbidden);
  const tokens = argv;
  const enabled = []; let all = false;
  for (let i = 0; i < tokens.length; i += 1) {
    const t = tokens[i];
    const take = (v) => { for (const p of String(v).split(/[,\s]+/)) if (p) enabled.push(p); };
    if (t === "--all-features") all = true;
    else if (["--features", "-F", "-f", "--feature"].includes(t)) { if (i + 1 < tokens.length) take(tokens[i + 1]); }
    else if (t.startsWith("--features=")) take(t.slice("--features=".length));
    else if (/^-F.+/.test(t)) take(t.slice(2));
  }
  const findings = [];
  for (const item of enabled) {
    const name = item.includes("/") ? item.slice(item.lastIndexOf("/") + 1) : item;
    if (allowDevtools && REGISTRY.conditionalForbiddenFeatures["content-only"].includes(name)) continue;
    if (deny.has(name) || deny.has(item.replace("?/", "/"))) findings.push({ layer: "feature-closure", rule: `forbidden-feature ${name}`, file: "<command>", reason: `forbidden-feature ${name}: build command enables \`${item}\`` });
  }
  if (all) findings.push({ layer: "feature-closure", rule: "forbidden-feature all-features", file: "<command>", reason: "forbidden-feature all-features: build command enables every feature, including test-mode" });
  return findings;
}

export function parseInventory(text, label = "switches.json") {
  const issues = [];
  let doc;
  try { doc = JSON.parse(text); } catch (error) { return { doc: null, issues: [{ layer: "inventory", rule: "inventory-invalid", file: label, reason: `inventory-invalid: ${label} is not valid JSON (${error.message})` }] }; }
  const bad = (reason) => issues.push({ layer: "inventory", rule: "inventory-invalid", file: label, reason: `inventory-invalid: ${reason}` });
  if (doc?.schema !== 1) bad("`schema` must be 1");
  if (typeof doc?.app !== "string" || !doc.app) bad("`app` must be a non-empty string");
  if (!Array.isArray(doc?.switches)) { bad("`switches` must be an array"); return { doc, issues }; }
  const names = new Set();
  for (const entry of doc.switches) {
    const where = `switch \`${entry?.name}\``;
    if (typeof entry?.name !== "string" || !entry.name) { bad("every switch needs a `name`"); continue; }
    if (names.has(entry.name)) bad(`${where} is listed twice`);
    names.add(entry.name);
    if (OWNER_SESSION_SET.has(entry.name) || entry.class === "S8") {
      issues.push({ layer: "inventory", rule: "owner-session-declared", file: label, reason: `owner-session-declared: ${where} is an owner-session option (class S8) owned by the crate ${CONTROL_CRATE}; an app's switches.json may not list it` });
      continue;
    }
    if (!CLASSES.has(entry.class)) bad(`${where}: \`class\` must be one of S1..S7`);
    if (!CHANNELS.has(entry.channel)) bad(`${where}: \`channel\` must be one of ${[...CHANNELS].join(", ")}`);
    if (FORBIDDEN_CLASSES.has(entry.class)) {
      if (typeof entry.compiledOut !== "string" || !COMPILED_OUT.test(entry.compiledOut)) {
        issues.push({ layer: "inventory", rule: "not-compiled-out", file: label, reason: `not-compiled-out: ${where} is class ${entry.class} and must declare \`compiledOut\` as feature:<name>, cfg:test, cfg:debug_assertions or swift:<CONDITION> (release builds may not contain it)` });
      }
      if (entry.releasePresence !== undefined) {
        const presence = entry.releasePresence;
        if (!presence || typeof presence !== "object" || Array.isArray(presence)) bad(`${where}: \`releasePresence\` must be { mechanism, owner, anchor }`);
        else {
          if (!PRESENCE_MECHANISMS.has(presence.mechanism)) bad(`${where}: releasePresence.mechanism must be one of ${[...PRESENCE_MECHANISMS].join(", ")}`);
          if (!PRESENCE_OWNERS.has(presence.owner)) bad(`${where}: releasePresence.owner must be crate or app`);
          if (presence.owner === "app" && !/^[^:\s][^:]*:[1-9][0-9]*$/.test(presence.anchor ?? "")) bad(`${where}: releasePresence.anchor must be <path>:<line> where release code scrubs, clears or sets the name (owner app)`);
          if (SWIFT_COMPILED_OUT.test(entry.compiledOut ?? "")) bad(`${where}: releasePresence is proven for Rust cfg/feature enclosures only; a swift:<CONDITION> entry cannot carry it`);
        }
      }
    } else if (entry.class === "S6") {
      if (!["bool", "int", "enum"].includes(entry.valueType)) bad(`${where}: class S6 needs a bounded \`valueType\` (bool, int or enum)`);
    } else if (entry.class === "S7") {
      if (entry.channel !== "env") bad(`${where}: class S7 is a value handed to a child process in its environment; \`channel\` must be env`);
      const handoff = entry.handoff;
      if (!handoff || typeof handoff !== "object" || Array.isArray(handoff) || !ANCHOR.test(handoff.setBy ?? "") || !ANCHOR.test(handoff.clearedAt ?? "")) {
        bad(`${where}: class S7 needs \`handoff\`: { setBy: "<path>:<line>", clearedAt: "<path>:<line>" } (where the app sets it on its child, and where the child removes it after reading)`);
      }
    } else if (entry.class === "S5") {
      if (entry.userGesture !== true) bad(`${where}: class S5 needs \`userGesture: true\` (chosen by a picker, saved preference or the user's own argument)`);
    }
    if (entry.releasePresence !== undefined && !FORBIDDEN_CLASSES.has(entry.class)) bad(`${where}: releasePresence applies to S1-S4 entries only`);
  }
  if (doc.buildConstants !== undefined) {
    if (!Array.isArray(doc.buildConstants)) bad("`buildConstants` must be an array");
    else {
      const denied = new Set(REGISTRY.denyNames.map((d) => d.name));
      for (const constant of doc.buildConstants) {
        const where = `build constant \`${constant?.name}\``;
        if (typeof constant?.name !== "string" || !constant.name) { bad("every build constant needs a `name`"); continue; }
        if (names.has(constant.name)) bad(`${where} is also listed under switches (a name is either a switch or a build constant)`);
        names.add(constant.name);
        if (!BUILD_CONSTANT_CHANNELS.has(constant.channel)) bad(`${where}: \`channel\` must be one of ${[...BUILD_CONSTANT_CHANNELS].join(", ")}`);
        if (constant.buildTimeOnly !== true) bad(`${where}: \`buildTimeOnly: true\` is required (the builder supplies it when compiling and no caller can supply it at run time)`);
        if (constant.channel === "vite-define" && !/^VITE_/.test(constant.name)) bad(`${where}: a vite-define constant is a \`VITE_*\` name`);
        if (denied.has(constant.name)) bad(`${where} is a deny-listed selector name; a selector cannot be declared a build constant`);
      }
    }
  }
  return { doc, issues };
}

const SOURCE_EXT = new Set([".rs", ".ts", ".tsx", ".js", ".mjs", ".cjs", ".jsx", ".vue", ".svelte", ".swift", ".c", ".cc", ".cpp", ".h", ".m", ".mm"]);
const SKIP_DIRS = new Set(["node_modules", "target", "dist", "build", ".git", "tests", "__tests__", "benches", "examples", "fixtures", "test", "coverage", ".vite", ".right-release", "deriveddata", "sourcepackages", ".build", ".swiftpm"]);
const skipDir = (name) => SKIP_DIRS.has(name.toLowerCase()) || /(?:^|[a-z0-9])(?:UI)?Tests$/.test(name);
const TEST_FILE = /(\.test\.|\.spec\.|_tests?\.rs$|^tests?\.rs$)/;

const CARGO_COMPILE_TIME = /\b(?:option_)?env!\(\s*"([^"]+)"/g;
const CARGO_SET = /^(CARGO|CARGO_(PKG_[A-Z_]+|MANIFEST_DIR|MANIFEST_PATH|CRATE_NAME|BIN_NAME|BIN_EXE_[A-Za-z0-9_-]+|PRIMARY_PACKAGE|TARGET_TMPDIR|RUSTC_CURRENT_DIR)|OUT_DIR)$/;
const CARGO_BUILD_SCRIPT_SET = /^(OUT_DIR|TARGET|HOST|PROFILE|DEBUG|OPT_LEVEL|NUM_JOBS|RUSTC|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|RUSTC_LINKER|RUSTDOC|CARGO_ENCODED_RUSTFLAGS|CARGO_MAKEFLAGS|CARGO_CFG_[A-Z0-9_]+|CARGO_FEATURE_[A-Z0-9_]+|CARGO_MANIFEST_LINKS|DEP_[A-Z0-9_]+)$/;
const IMPORT_META_ENV_DOT = /import\.meta\.env\.([A-Za-z_][A-Za-z0-9_]*)/g;
const IMPORT_META_ENV_INDEX = /import\.meta\.env\[\s*["']([^"']+)["']\s*\]/g;
const COMPILE_TIME_READS = new Set([CARGO_COMPILE_TIME, IMPORT_META_ENV_DOT, IMPORT_META_ENV_INDEX]);
const LITERAL_READS = [
  /\b(?:std::)?env::var(?:_os)?\(\s*"([^"]+)"\s*\)/g,
  CARGO_COMPILE_TIME,
  /\bgetenv\(\s*"([^"]+)"\s*\)/g,
  /process\.env\.([A-Za-z_][A-Za-z0-9_]*)/g,
  /process\.env\[\s*["']([^"']+)["']\s*\]/g,
  IMPORT_META_ENV_DOT,
  IMPORT_META_ENV_INDEX,
  /environment\[\s*"([^"]+)"\s*\]/g,
  /\benv\s*=\s*"([^"]+)"/g,
  /\.env\(\s*"([^"]+)"\s*\)/g,
];
const BARE_IMPORT = /\buse\s+(?:std|core)::env::(?:var(?:_os)?\b|\{[^}]*\bvar(?:_os)?\b[^}]*\})/;
const BARE_LITERAL = /(?<![\w:.])var(?:_os)?\(\s*"([^"]+)"\s*\)/g;
const BARE_DYNAMIC = /(?<![\w:.])var(?:_os)?\(\s*[^")\s]/g;
const DYNAMIC_READS = [
  /\b(?:std::)?env::var(?:_os)?\(\s*[^")\s]/g,
  /\b(?:std::)?env::vars(?:_os)?\(\s*\)/g,
  /\bgetenv\(\s*[^")\s]/g,
  /process\.env\[\s*[^"'\]\s]/g,
  /import\.meta\.env\[\s*[^"'\]\s]/g,
];
const JS_BUILTINS = new Set(["MODE", "DEV", "PROD", "BASE_URL", "SSR", "NODE_ENV"]);

function gitListedFiles(root) {
  let r;
  try { r = spawnSync("git", ["-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], { encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true }); } catch { return null; }
  if (!r || r.error || r.status !== 0) return null;
  return String(r.stdout ?? "").split("\0").filter(Boolean);
}
function* listedSource(root, skipAbs, listed, wanted) {
  const skipped = [...skipAbs];
  for (const rel of listed) {
    const parts = rel.split("/");
    const name = parts.pop();
    if (parts.some(skipDir)) continue;
    const full = path.join(root, ...parts, name);
    if (skipped.some((dir) => full === dir || full.startsWith(dir + path.sep))) continue;
    if (!wanted(name)) continue;
    try { if (lstatSync(full).isFile()) yield full; } catch {  }
  }
}
function* walkSource(root, skipAbs = new Set()) {
  const listed = gitListedFiles(root);
  if (listed) { yield* listedSource(root, skipAbs, listed, (name) => SOURCE_EXT.has(path.extname(name)) && !TEST_FILE.test(name)); return; }
  const stack = [root];
  while (stack.length) {
    const dir = stack.pop();
    let entries;
    try { entries = readdirSync(dir, { withFileTypes: true }); } catch { continue; }
    for (const entry of entries) {
      const full = path.join(dir, entry.name);
      if (entry.isSymbolicLink()) continue;
      if (entry.isDirectory()) { if (!skipDir(entry.name) && !skipAbs.has(full)) stack.push(full); continue; }
      if (entry.isFile() && SOURCE_EXT.has(path.extname(entry.name)) && !TEST_FILE.test(entry.name)) yield full;
    }
  }
}

export function envHelperPatterns(envHelpers, problems = []) {
  if (envHelpers === undefined) return { literal: [], dynamic: [] };
  if (!Array.isArray(envHelpers) || !envHelpers.every((name) => typeof name === "string" && /^[A-Za-z_][A-Za-z0-9_]*$/.test(name))) {
    problems.push({ layer: "inventory", rule: "inventory-invalid", file: "releaseSwitches.envHelpers", reason: "inventory-invalid: releaseSwitches.envHelpers must be an array of macro or function names ([A-Za-z_][A-Za-z0-9_]*)" });
    return { literal: [], dynamic: [] };
  }
  return {
    literal: envHelpers.map((name) => new RegExp(`(?<![\\w$])${name}\\s*!?\\s*\\(\\s*"([^"]+)"`, "g")),
    dynamic: envHelpers.map((name) => new RegExp(`(?<!\\bfn\\s+)(?<![\\w$])${name}\\s*!?\\s*\\(\\s*[^")\\s]`, "g")),
  };
}

function* walkProjectFiles(root, skipAbs = new Set()) {
  const listed = gitListedFiles(root);
  if (listed) { yield* listedSource(root, skipAbs, listed, (name) => name === "project.pbxproj" || name === "Package.swift" || /\.xcconfig$/.test(name)); return; }
  const stack = [root];
  while (stack.length) {
    const dir = stack.pop();
    let entries;
    try { entries = readdirSync(dir, { withFileTypes: true }); } catch { continue; }
    for (const entry of entries) {
      const full = path.join(dir, entry.name);
      if (entry.isSymbolicLink()) continue;
      if (entry.isDirectory()) { if (!skipDir(entry.name) && !skipAbs.has(full)) stack.push(full); continue; }
      if (entry.isFile() && (entry.name === "project.pbxproj" || entry.name === "Package.swift" || /\.xcconfig$/.test(entry.name))) yield full;
    }
  }
}

const settingTokens = (value) => String(value).split(/[\s,()"']+/).filter(Boolean);

function swiftReleaseConditionFindings(walkRoots, skipAbs, sourceRoot, conditions) {
  if (conditions.size === 0) return [];
  const out = [];
  const flag = (file, condition, what) => out.push({ layer: "inventory", rule: "not-compiled-out", file: path.relative(sourceRoot, file), reason: `not-compiled-out: swift:${condition} is declared compiled out of release builds, but ${what}` });
  for (const file of walkRoots.flatMap((root) => [...walkProjectFiles(root, skipAbs)])) {
    let text;
    try { text = readFileSync(file, "utf8"); } catch { continue; }
    const base = path.basename(file);
    if (base === "project.pbxproj") {
      for (const block of text.matchAll(/buildSettings = \{([\s\S]*?)\n\s*\};\s*name = ([^;\n]+);/g)) {
        if (!/release/i.test(block[2])) continue;
        for (const setting of block[1].matchAll(/SWIFT_ACTIVE_COMPILATION_CONDITIONS(?:\[[^\]]*\])?\s*=\s*(\([^)]*\)|"[^"]*"|[^;]+);/g)) {
          const tokens = settingTokens(setting[1]);
          for (const condition of conditions) if (tokens.includes(condition)) flag(file, condition, `the ${block[2].trim()} build configuration defines it in SWIFT_ACTIVE_COMPILATION_CONDITIONS`);
        }
      }
    } else if (base === "Package.swift") {
      for (const call of text.matchAll(/\.define\(\s*"([A-Za-z_][A-Za-z0-9_]*)"([^\n]*)\)/g)) {
        if (conditions.has(call[1]) && !/\.debug\b/.test(call[2])) flag(file, call[1], "Package.swift defines it for every configuration (limit it with `.when(configuration: .debug)`)");
      }
    } else {
      for (const setting of text.matchAll(/^\s*SWIFT_ACTIVE_COMPILATION_CONDITIONS(\[[^\]]*\])?\s*=\s*([^\n]*)/gm)) {
        const applies = setting[1] ? /release/i.test(setting[1]) : !/debug/i.test(base);
        if (!applies) continue;
        const tokens = settingTokens(setting[2]);
        for (const condition of conditions) if (tokens.includes(condition)) flag(file, condition, `${base} defines it in SWIFT_ACTIVE_COMPILATION_CONDITIONS for Release`);
      }
    }
  }
  return out;
}

function lineOf(text, index) { let n = 1; for (let i = 0; i < index; i += 1) if (text.charCodeAt(i) === 10) n += 1; return n; }

export function sourceSwitchFindings({ sourceRoot, sourceRoots, inventoryText, inventoryLabel = "switches.json", extraDeny = [], skipRoots = [], envHelpers }) {
  const { doc, issues } = parseInventory(inventoryText, inventoryLabel);
  const findings = [...issues];
  const helpers = envHelperPatterns(envHelpers, findings);
  if (!doc || !Array.isArray(doc.switches)) return findings;
  const registered = new Set(doc.switches.map((s) => s.name));
  const entries = new Map(doc.switches.filter((s) => typeof s?.name === "string").map((s) => [s.name, s]));
  const constants = new Set((Array.isArray(doc.buildConstants) ? doc.buildConstants : []).filter((c) => typeof c?.name === "string").map((c) => c.name));
  const swiftConditions = new Set();
  const dynamicAllowed = new Set((doc.dynamicReads ?? []).map((d) => path.normalize(d.file)));
  const reads = new Set();
  const denyFlags = [...REGISTRY.denyNames, ...extraDeny.map((n) => ({ name: typeof n === "string" ? n : n.name }))].map((d) => d.name).filter((n) => n.startsWith("-"));
  const walkRoots = Array.isArray(sourceRoots) && sourceRoots.length ? sourceRoots : [sourceRoot];
  const skipAbs = new Set((skipRoots ?? []).map((dir) => path.resolve(sourceRoot, dir)));
  const ownerCrateCache = new Map();
  for (const file of walkRoots.flatMap((walkRoot) => [...walkSource(walkRoot, skipAbs)])) {
    let text;
    try { text = readFileSync(file, "utf8"); } catch { continue; }
    const rel = path.relative(sourceRoot, file);
    const bare = BARE_IMPORT.test(text) && /\.rs$/.test(file);
    const buildScript = path.basename(file) === "build.rs";
    if (owningCrateName(file, { stopAt: sourceRoot, cache: ownerCrateCache }) !== CONTROL_CRATE) {
      for (const hit of ownerSessionHits(text)) {
        findings.push({ layer: "inventory", rule: "owner-session-read-outside-owner", file: `${rel}:${lineOf(text, hit.index)}`, reason: `owner-session-read-outside-owner: \`${hit.name}\` is an owner-session option (class S8); only the published crate ${CONTROL_CRATE} may name it, and this file is not in that crate` });
      }
    }
    for (const pattern of [...LITERAL_READS, ...helpers.literal, ...(bare ? [BARE_LITERAL] : [])]) {
      pattern.lastIndex = 0;
      for (let m = pattern.exec(text); m; m = pattern.exec(text)) {
        const name = m[1];
        if (OWNER_SESSION_SET.has(name)) continue;
        if (JS_BUILTINS.has(name) && /\.(ts|tsx|js|mjs|cjs|jsx|vue|svelte)$/.test(file)) continue;
        if (pattern === CARGO_COMPILE_TIME && CARGO_SET.test(name)) continue;
        if (buildScript && (CARGO_SET.test(name) || CARGO_BUILD_SCRIPT_SET.test(name))) continue;
        if (OS_PROVIDED.has(name) && !registered.has(name)) continue;
        if (constants.has(name)) {
          reads.add(name);
          if (!COMPILE_TIME_READS.has(pattern)) findings.push({ layer: "inventory", rule: "build-constant-runtime-read", file: `${rel}:${lineOf(text, m.index)}`, reason: `build-constant-runtime-read: \`${name}\` is declared a builder-supplied build-time constant (buildConstants) but is read at run time here; read it with option_env!/env! or import.meta.env, or register it as a switch` });
          continue;
        }
        reads.add(name);
        const entry = entries.get(name);
        const swift = entry && FORBIDDEN_CLASSES.has(entry.class) ? SWIFT_COMPILED_OUT.exec(entry.compiledOut ?? "") : null;
        if (swift) {
          if (!/\.swift$/.test(file)) findings.push({ layer: "inventory", rule: "not-compiled-out", file: `${rel}:${lineOf(text, m.index)}`, reason: `not-compiled-out: \`${name}\` is declared compiledOut ${entry.compiledOut} (a Swift condition) but is read in a file that is not Swift` });
          else if (!swiftConditionEnclosed(text, m.index, swift[1])) findings.push({ layer: "inventory", rule: "not-compiled-out", file: `${rel}:${lineOf(text, m.index)}`, reason: `not-compiled-out: \`${name}\` is declared compiledOut ${entry.compiledOut} but this read is not inside an \`#if ${swift[1]}\` branch (\`#else\`, \`||\` and \`!\` do not count)` });
        }
        if (!registered.has(name)) findings.push({ layer: "inventory", rule: "unregistered-read", file: `${rel}:${lineOf(text, m.index)}`, reason: `unregistered-read: \`${name}\` is read here but is not listed in ${inventoryLabel}` });
      }
    }
    if (!dynamicAllowed.has(path.normalize(rel))) {
      for (const pattern of [...DYNAMIC_READS, ...helpers.dynamic, ...(bare ? [BARE_DYNAMIC] : [])]) {
        pattern.lastIndex = 0;
        for (let m = pattern.exec(text); m; m = pattern.exec(text)) {
          findings.push({ layer: "inventory", rule: "dynamic-read", file: `${rel}:${lineOf(text, m.index)}`, reason: `dynamic-read: an environment read with a non-literal name cannot be inventoried; list the file under \`dynamicReads\` in ${inventoryLabel} with a reason, or use a literal name` });
        }
      }
    }
    for (const flag of denyFlags) {
      const literal = `"${flag}"`;
      for (let at = text.indexOf(literal); at >= 0; at = text.indexOf(literal, at + 1)) {
        reads.add(flag);
        if (!registered.has(flag)) findings.push({ layer: "inventory", rule: "unregistered-read", file: `${rel}:${lineOf(text, at)}`, reason: `unregistered-read: deny-listed flag \`${flag}\` appears here but is not listed in ${inventoryLabel}` });
      }
    }
  }
  for (const entry of doc.switches) {
    const swift = FORBIDDEN_CLASSES.has(entry?.class) ? SWIFT_COMPILED_OUT.exec(entry.compiledOut ?? "") : null;
    if (swift) swiftConditions.add(swift[1]);
  }
  findings.push(...swiftReleaseConditionFindings(walkRoots, skipAbs, sourceRoot, swiftConditions));
  findings.push(...handoffFindings(doc, sourceRoot, inventoryLabel));
  return findings;
}

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const ownerNameMatches = (pattern, name) => (pattern.endsWith("*") ? name.startsWith(pattern.slice(0, -1)) : pattern === name);
const treeHasCrate = (treeText, crate) => typeof treeText === "string" && new RegExp(`(^|[^A-Za-z0-9_-])${escapeRegExp(crate)} v[0-9]`, "m").test(treeText);
const PRESENCE_CALL = { scrub: /(?:env_remove|remove_var|env_clear|scrub\w*|clear\w*|retain)/, clear: /(?:env_remove|remove_var|env_clear|scrub\w*|clear\w*|retain)/, set: /(?:set_var|\.envs?\s*\(|\bset\w*\s*\()/ };

function anchorCallProblem(sourceRoot, name, anchor, call, what, alias = null) {
  if (!sourceRoot) return "has no source root to read its anchor from";
  const [rel, line] = [anchor.slice(0, anchor.lastIndexOf(":")), Number(anchor.slice(anchor.lastIndexOf(":") + 1))];
  const base = path.resolve(sourceRoot);
  const abs = path.resolve(base, rel);
  if (!within(base, abs)) return `anchor ${anchor} escapes the app root`;
  let lines;
  try { lines = readFileSync(abs, "utf8").split(/\r?\n/); } catch { return `anchor ${anchor}: the file does not exist`; }
  if (line > lines.length) return `anchor ${anchor}: the file has only ${lines.length} lines`;
  const window = lines.slice(Math.max(0, line - 3), line + 2).join("\n");
  const named = window.includes(`"${name}"`) || (alias && new RegExp(`\\b${alias}\\b`).test(window));
  if (!named) return `anchor ${anchor} does not show the literal "${name}"${alias ? ` or its constant ${alias}` : ""} within two lines`;
  if (!call.test(window)) return `anchor ${anchor} shows the name but no ${what} (${call.source})`;
  return null;
}

function constantNamed(sourceRoot, anchor, name) {
  if (!sourceRoot) return null;
  const [rel, line] = [anchor.slice(0, anchor.lastIndexOf(":")), Number(anchor.slice(anchor.lastIndexOf(":") + 1))];
  const base = path.resolve(sourceRoot);
  const abs = path.resolve(base, rel);
  if (!within(base, abs)) return null;
  let text;
  try { text = readFileSync(abs, "utf8").split(/\r?\n/)[line - 1] ?? ""; } catch { return null; }
  const m = /\b(?:const|static|let)\s+([A-Za-z_][A-Za-z0-9_]*)\b[^=]*=\s*"([^"]*)"/.exec(text);
  return m && m[2] === name ? m[1] : null;
}

export function handoffFindings(doc, sourceRoot, inventoryLabel = "switches.json") {
  const findings = [];
  for (const entry of doc?.switches ?? []) {
    if (entry?.class !== "S7" || !ANCHOR.test(entry.handoff?.setBy ?? "") || !ANCHOR.test(entry.handoff?.clearedAt ?? "")) continue;
    let alias = null;
    if (entry.handoff.nameConst !== undefined) {
      const declared = ANCHOR.test(entry.handoff.nameConst ?? "") ? constantNamed(sourceRoot, entry.handoff.nameConst, entry.name) : null;
      if (!declared) { findings.push({ layer: "inventory", rule: "inventory-invalid", file: inventoryLabel, reason: `inventory-invalid: switch \`${entry.name}\` (class S7 handoff): handoff.nameConst ${entry.handoff.nameConst} does not declare a constant equal to "${entry.name}"` }); continue; }
      alias = declared;
    }
    for (const [anchor, call, what] of [[entry.handoff.setBy, HANDOFF_SET, "call that sets it on a child process"], [entry.handoff.clearedAt, HANDOFF_CLEAR, "call that removes it from the environment"]]) {
      const problem = anchorCallProblem(sourceRoot, entry.name, anchor, call, what, alias);
      if (problem) findings.push({ layer: "inventory", rule: "inventory-invalid", file: inventoryLabel, reason: `inventory-invalid: switch \`${entry.name}\` (class S7 handoff): ${problem}` });
    }
  }
  return findings;
}

function presenceAnchorProblem(sourceRoot, entry) {
  const presence = entry.releasePresence;
  if (!sourceRoot) return "has no source root to read its anchor from";
  const [rel, line] = [presence.anchor.slice(0, presence.anchor.lastIndexOf(":")), Number(presence.anchor.slice(presence.anchor.lastIndexOf(":") + 1))];
  const base = path.resolve(sourceRoot);
  const abs = path.resolve(base, rel);
  if (!within(base, abs)) return `anchor ${presence.anchor} escapes the app root`;
  let lines;
  try { lines = readFileSync(abs, "utf8").split(/\r?\n/); } catch { return `anchor ${presence.anchor}: the file does not exist`; }
  if (line > lines.length) return `anchor ${presence.anchor}: the file has only ${lines.length} lines`;
  const window = lines.slice(Math.max(0, line - 3), line + 2).join("\n");
  if (!window.includes(`"${entry.name}"`)) return `anchor ${presence.anchor} does not show the literal "${entry.name}" within two lines`;
  if (!PRESENCE_CALL[presence.mechanism].test(window)) return `anchor ${presence.anchor} shows the name but no ${presence.mechanism} call (${PRESENCE_CALL[presence.mechanism].source})`;
  return null;
}

export function enclosingCfgFindings({ sourceRoot, sourceRoots, skipRoots = [], entries, envHelpers }) {
  const findings = [];
  const wanted = new Map(entries.map((entry) => [entry.name, entry]));
  if (wanted.size === 0) return findings;
  const helpers = envHelperPatterns(envHelpers);
  const walkRoots = Array.isArray(sourceRoots) && sourceRoots.length ? sourceRoots : [sourceRoot];
  const skipAbs = new Set((skipRoots ?? []).map((dir) => path.resolve(sourceRoot, dir)));
  const files = walkRoots.flatMap((root) => [...walkSource(root, skipAbs)]).map((file) => { try { return { file, text: readFileSync(file, "utf8") }; } catch { return null; } }).filter(Boolean);
  const gates = rustFileGates(files.filter(({ file }) => /\.rs$/.test(file)));
  for (const { file, text } of files) {
    const rust = /\.rs$/.test(file);
    const rel = path.relative(sourceRoot, file);
    const ranges = new Map();
    for (const pattern of [...LITERAL_READS, ...helpers.literal, ...(rust && BARE_IMPORT.test(text) ? [BARE_LITERAL] : [])]) {
      pattern.lastIndex = 0;
      for (let m = pattern.exec(text); m; m = pattern.exec(text)) {
        const entry = wanted.get(m[1]);
        if (!entry) continue;
        const predicate = cfgPredicateOf(entry.compiledOut);
        let gated = false;
        if (rust && predicate) {
          if (!ranges.has(predicate)) ranges.set(predicate, rustCfgGatedRanges(text, predicate));
          gated = ranges.get(predicate).some(([start, end]) => m.index >= start && m.index < end) || (gates.get(file) ?? []).some((expr) => cfgImplies(expr, predicate));
        }
        if (!gated) findings.push({ layer: "binary", rule: "read-not-gated", name: entry.name, file: `${rel}:${lineOf(text, m.index)}`, reason: `read-not-gated: \`${entry.name}\` is declared with releasePresence, but this read is not inside an item under \`#[cfg(${predicate ?? entry.compiledOut})]\` (\`cfg!()\`, a runtime branch and non-Rust files are not enclosures), so release code can read it` });
      }
    }
  }
  return findings;
}

export function releasePresenceFindings({ inventoryText, treeText, sourceRoot, sourceRoots, skipRoots, envHelpers }) {
  const accepted = new Set(); const findings = [];
  const { doc, issues } = parseInventory(inventoryText);
  if (!doc || issues.length || !Array.isArray(doc.switches)) return { accepted, findings };
  const claims = doc.switches.filter((entry) => FORBIDDEN_CLASSES.has(entry.class) && entry.releasePresence && COMPILED_OUT.test(entry.compiledOut ?? ""));
  if (claims.length === 0) return { accepted, findings };
  const unproven = (entry, why) => findings.push({ layer: "binary", rule: "release-presence-unproven", file: "switches.json", reason: `release-presence-unproven: \`${entry.name}\` ${why}; its name stays denied in release binaries` });
  const proven = [];
  for (const entry of claims) {
    const presence = entry.releasePresence;
    if (presence.owner === "crate") {
      const owner = REGISTRY.presenceOwners.find((candidate) => ownerNameMatches(candidate.name, entry.name) && candidate.mechanism === presence.mechanism);
      if (!owner) unproven(entry, `claims owner crate but the registry names no presenceOwners entry that ${presence.mechanism}s it`);
      else if (!treeHasCrate(treeText, owner.crate)) unproven(entry, `claims owner crate \`${owner.crate}\`, which is not in the resolved cargo tree`);
      else proven.push(entry);
    } else {
      const problem = presenceAnchorProblem(sourceRoot, entry);
      if (problem) unproven(entry, problem); else proven.push(entry);
    }
  }
  if (proven.length === 0) return { accepted, findings };
  if (!sourceRoot) { for (const entry of proven) unproven(entry, "has no source root to prove its reads are cfg-gated"); return { accepted, findings }; }
  const gate = enclosingCfgFindings({ sourceRoot, sourceRoots, skipRoots, entries: proven, envHelpers });
  const ungated = new Set(gate.map((finding) => finding.name));
  for (const entry of proven) if (!ungated.has(entry.name)) accepted.add(entry.name);
  findings.push(...gate);
  return { accepted, findings };
}

export function denyNamesFor({ denyNames = REGISTRY.denyNames, appForbid = [] } = {}) {
  const out = new Map();
  for (const entry of denyNames) out.set(entry.name, entry.class ?? "S1");
  for (const item of appForbid) {
    const name = typeof item === "string" ? item : item.name;
    if (name && !out.has(name)) out.set(name, typeof item === "string" ? "S1" : item.class ?? "S1");
  }
  return out;
}

function needlesFor(denyMap) {
  const needles = [{ rule: "test-mode-capability", name: TEST_MODE_MARKER, buffers: [Buffer.from(TEST_MODE_MARKER, "latin1"), Buffer.from(TEST_MODE_MARKER, "utf16le")] }];
  for (const [name, cls] of denyMap) needles.push({ rule: "release-switch-names", name, cls, buffers: [Buffer.from(name, "latin1"), Buffer.from(name, "utf16le")] });
  for (const name of OWNER_SESSION_NAMES) if (!denyMap.has(name)) needles.push({ rule: "owner-session-name", name, cls: "S8", buffers: [Buffer.from(name, "latin1"), Buffer.from(name, "utf16le")] });
  return needles;
}

class SwitchScanner {
  constructor(denyMap) {
    this.needles = needlesFor(denyMap);
    this.max = Math.max(...this.needles.flatMap((n) => n.buffers.map((b) => b.length)));
    this.tail = Buffer.alloc(0); this.hits = new Map();
  }
  push(chunk) {
    const window = this.tail.length ? Buffer.concat([this.tail, chunk]) : chunk;
    for (const needle of this.needles) {
      if (this.hits.has(needle.name)) continue;
      if (needle.buffers.some((b) => window.includes(b))) this.hits.set(needle.name, needle);
    }
    this.tail = Buffer.from(window.subarray(Math.max(0, window.length - (this.max - 1))));
  }
  ownerSessionNames() {
    return [...this.hits.values()].filter((n) => n.rule === "owner-session-name").map((n) => n.name);
  }
  findings(file) {
    return [...this.hits.values()].filter((n) => n.rule !== "owner-session-name").map((n) => ({ layer: "binary", rule: n.rule, file, reason: n.rule === "test-mode-capability"
      ? `test-mode-capability: contains ${TEST_MODE_MARKER} (the \`test-mode\` capability is compiled in)`
      : `release-switch-names: contains the ${n.cls} selector name \`${n.name}\` (release code must not read it)` }));
  }
}

export function ownerSessionBinaryFindings({ names = [], binaryPaths = [], lockText, pin }) {
  if (names.length === 0) return [];
  const where = binaryPaths.join(", ");
  const list = [...names].sort().join(", ");
  if (lockText == null) return [{ layer: "binary", rule: "owner-session-without-pinned-control", file: where, reason: `owner-session-without-pinned-control: the binary contains the owner-session name(s) ${list} but no Cargo.lock was read, so nothing shows they come from the published ${CONTROL_CRATE}` }];
  if (pinnedControlEntry(lockText, pin ?? loadControlPin())) return [];
  return [{ layer: "binary", rule: "owner-session-without-pinned-control", file: where, reason: `owner-session-without-pinned-control: the binary contains the owner-session name(s) ${list} but Cargo.lock has no pinned release of the published ${CONTROL_CRATE}, so some other code reads them` }];
}

export function bufferSwitchFindings(buffer, { denyMap = denyNamesFor(), file = "<buffer>" } = {}) {
  const bytes = Buffer.from(buffer);
  if (!isNativeBinaryHeader(bytes.subarray(0, 4))) return [];
  const scanner = new SwitchScanner(denyMap);
  for (let at = 0; at < bytes.length; at += CHUNK) scanner.push(bytes.subarray(at, Math.min(bytes.length, at + CHUNK)));
  return scanner.findings(file);
}

function scanFile(file, denyMap) {
  const fd = openSync(file, "r");
  try {
    const head = Buffer.alloc(4);
    const got = readSync(fd, head, 0, 4, 0);
    if (!isNativeBinaryHeader(head.subarray(0, got))) return null;
    const scanner = new SwitchScanner(denyMap);
    const hash = createHash("sha256");
    const buffer = Buffer.alloc(CHUNK);
    let bytes = 0;
    for (;;) {
      const read = readSync(fd, buffer, 0, CHUNK, null);
      if (read === 0) break;
      const chunk = buffer.subarray(0, read);
      hash.update(chunk); bytes += read; scanner.push(chunk);
    }
    return { sha256: hash.digest("hex"), bytes, findings: scanner.findings(file), ownerSession: scanner.ownerSessionNames() };
  } finally { closeSync(fd); }
}

export function scanSwitchPaths(paths, { denyMap = denyNamesFor() } = {}) {
  const findings = []; const files = []; const ownerSession = new Set();
  const visit = (target) => {
    let st;
    try { st = lstatSync(target); } catch { return; }
    if (st.isSymbolicLink()) return;
    if (st.isDirectory()) { for (const name of readdirSync(target).sort()) visit(path.join(target, name)); return; }
    if (!st.isFile()) return;
    const result = scanFile(target, denyMap);
    if (!result) return;
    files.push({ file: target, sha256: result.sha256, bytes: result.bytes });
    findings.push(...result.findings);
    for (const name of result.ownerSession) ownerSession.add(name);
  };
  for (const target of paths) visit(target);
  return { findings, receipt: { files, binaries: files.length }, ownerSession: [...ownerSession] };
}

export function binaryNamesPresent(paths, names) {
  const present = new Set(); let binaries = 0;
  const visit = (target) => {
    let st;
    try { st = lstatSync(target); } catch { return; }
    if (st.isSymbolicLink()) return;
    if (st.isDirectory()) { for (const name of readdirSync(target).sort()) visit(path.join(target, name)); return; }
    if (!st.isFile()) return;
    const fd = openSync(target, "r");
    try {
      const head = Buffer.alloc(4);
      const got = readSync(fd, head, 0, 4, 0);
      if (!isNativeBinaryHeader(head.subarray(0, got))) return;
      binaries += 1;
      const scanner = new SwitchScanner(new Map(names.map((name) => [name, "S1"])));
      const buffer = Buffer.alloc(CHUNK);
      for (;;) {
        const read = readSync(fd, buffer, 0, CHUNK, null);
        if (read === 0) break;
        scanner.push(buffer.subarray(0, read));
      }
      for (const name of names) if (scanner.hits.has(name)) present.add(name);
    } finally { closeSync(fd); }
  };
  for (const target of paths) visit(target);
  return { present, binaries };
}

export function releaseSwitchFindings({ treeText, commands = [], sourceRoot, sourceRoots, skipRoots, inventoryText, binaryPaths = [], appForbid = [], requireBinary = true, bypass = [], remoteHost, remoteLoopback, devtools, envHelpers, presenceAccepted = [], lockText, controlPin } = {}) {
  const findings = [];
  const bypassed = new Set(bypass);
  const presence = sourceRoot && inventoryText != null ? releasePresenceFindings({ inventoryText, treeText, sourceRoot, sourceRoots, skipRoots, envHelpers }) : { accepted: new Set(), findings: [] };
  const presentOk = new Set([...presenceAccepted, ...presence.accepted]);
  findings.push(...presence.findings);
  const denyMap = denyNamesFor({ appForbid: [...appForbid, ...(inventoryText != null ? inventoryDenyNames(inventoryText) : [])] });
  for (const name of presentOk) denyMap.delete(name);
  if (!bypassed.has("feature-closure")) {
    if (treeText != null) {
      findings.push(...featureClosureFindings(treeText, { allowDevtools: devtools?.mode === "content-only" }));
      findings.push(...remoteServiceFindings(treeText, { remoteHost }));
      findings.push(...remoteLoopbackFindings(treeText, { remoteLoopback }));
    }
    for (const argv of commands) findings.push(...commandSwitchFindings(argv, { allowDevtools: devtools?.mode === "content-only" }));
  }
  if (sourceRoot && inventoryText != null) findings.push(...sourceSwitchFindings({ sourceRoot, sourceRoots, skipRoots, inventoryText, extraDeny: appForbid, envHelpers }));
  if (lockText != null) findings.push(...controlServiceLockFindings({ lockText, pin: controlPin ?? loadControlPin() }));
  let receipt = { files: [], binaries: 0 };
  if (binaryPaths.length) {
    const scanned = scanSwitchPaths(binaryPaths, { denyMap });
    findings.push(...scanned.findings); receipt = scanned.receipt;
    findings.push(...ownerSessionBinaryFindings({ names: scanned.ownerSession, binaryPaths, lockText, pin: controlPin }));
    if (requireBinary && receipt.binaries === 0 && findings.length === 0) findings.push({ layer: "binary", rule: "unscannable", file: binaryPaths.join(", "), reason: "unscannable: no Mach-O, PE or ELF file found to scan; cannot verify" });
  }
  return { findings, receipt };
}

export function assertNoReleaseSwitches(input, label = "release") {
  const { findings, receipt } = releaseSwitchFindings(input);
  if (findings.length === 0) return receipt;
  throw new Error(
    `${label}: release code must not contain or read a test, data-root, executable, library or identity selector; `
    + `${findings.length} finding(s):\n${findings.map((f) => `- ${f.file}: ${f.reason}`).join("\n")}\n`
    + "Build release and update tiers without the `test-mode` feature, and register every environment read in the app's switches.json.",
  );
}

export function localCrateDirsFromTree(treeText, root) {
  const dirs = new Set();
  const base = path.resolve(root);
  for (const m of String(treeText ?? "").matchAll(/ v\S+(?: \(proc-macro\))? \(([^)]+)\)/g)) {
    if (!path.isAbsolute(m[1])) continue;
    const dir = path.resolve(m[1]);
    if (dir === base || dir.startsWith(base + path.sep)) dirs.add(dir);
  }
  return [...dirs].sort();
}

const NON_SHIPPED_SKIP = new Set(["node_modules", "target", ".git"]);
function hasMarkerFile(dir, marker, depth = 0) {
  if (depth > 6) return false;
  let entries;
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return false; }
  for (const entry of entries) {
    if (entry.isFile() && entry.name === marker) return true;
    if (entry.isDirectory() && !entry.isSymbolicLink() && !NON_SHIPPED_SKIP.has(entry.name) && hasMarkerFile(path.join(dir, entry.name), marker, depth + 1)) return true;
  }
  return false;
}
const hasPackageJson = (dir) => hasMarkerFile(dir, "package.json");
const hasSwiftPackage = (dir) => hasMarkerFile(dir, "Package.swift");
const within = (outer, inner) => inner === outer || inner.startsWith(outer + path.sep);

const readJsonSafe = (file) => { try { return JSON.parse(readFileSync(file, "utf8")); } catch { return null; } };
const readTextSafe = (file) => { try { return readFileSync(file, "utf8"); } catch { return ""; } };
const BUILD_HOOKS = ["beforeBuildCommand", "beforeDevCommand", "beforeBundleCommand"];

function commandRefs(base, commands, scripts) {
  const refs = new Set();
  const seen = new Set();
  const visit = (command, depth) => {
    for (const raw of String(command).split(/\s+|&&|\|\||[;|]/)) {
      const tokens = [raw.replace(/^['"]+|['"]+$/g, "")];
      if (raw.includes("=")) tokens.push(raw.slice(raw.indexOf("=") + 1).replace(/^['"]+|['"]+$/g, ""));
      for (const token of tokens) {
        if (!token || token.startsWith("-") || /^[a-z][a-z0-9+.-]*:\/\//i.test(token)) continue;
        if (!/[\\/]|\.[A-Za-z0-9]+$/.test(token)) continue;
        const abs = path.resolve(base, token);
        if (abs !== base && within(base, abs) && existsSync(abs)) refs.add(abs);
      }
    }
    if (depth >= 4) return;
    for (const m of String(command).matchAll(/\b(?:pnpm|npm|yarn|bun)\s+(?:run\s+)?([A-Za-z0-9:_.-]+)/g)) {
      const name = m[1];
      if (Object.hasOwn(scripts, name) && !seen.has(name)) { seen.add(name); visit(scripts[name], depth + 1); }
    }
  };
  commands.forEach((c) => visit(c, 0));
  return refs;
}

function rootFrontendDirs(base) {
  const dirs = new Set();
  const typeChecked = new Set();
  const add = (rel, into = dirs) => {
    const abs = path.resolve(base, rel);
    if (abs !== base && within(base, abs) && existsSync(abs)) into.add(abs);
  };
  add("src"); add("public");
  for (const m of readTextSafe(path.join(base, "index.html")).matchAll(/\b(?:src|href)\s*=\s*["']([^"'#?]+)["']/g)) if (!/^[a-z][a-z0-9+.-]*:|^\/\//i.test(m[1])) add(m[1].replace(/^\//, ""));
  for (const entry of readdirSafe(base)) {
    if (!/^vite\.config\./.test(entry)) continue;
    for (const m of readTextSafe(path.join(base, entry)).matchAll(/["'`]([^"'`\n]+)["'`]/g)) add(m[1].replace(/^\//, ""));
  }
  const ts = readTextSafe(path.join(base, "tsconfig.json"));
  for (const m of ts.matchAll(/"(?:include|files)"\s*:\s*\[([^\]]*)\]/g)) {
    for (const q of m[1].matchAll(/"([^"]+)"/g)) add(q[1].split(/[*?{[]/)[0].replace(/\/$/, "") || ".", typeChecked);
  }
  return { dirs, typeChecked };
}

function frontendEntryFiles(base) {
  const entries = new Set();
  const addFile = (rel) => {
    const abs = path.resolve(base, String(rel).replace(/^\//, ""));
    if (within(base, abs) && JS_SOURCE.test(abs) && existsSync(abs)) entries.add(abs);
  };
  for (const m of readTextSafe(path.join(base, "index.html")).matchAll(/<script\b[^>]*\bsrc\s*=\s*["']([^"'#?]+)["']/gi)) if (!/^[a-z][a-z0-9+.-]*:|^\/\//i.test(m[1])) addFile(m[1]);
  for (const stem of ["main", "index"]) for (const ext of ["ts", "tsx", "js", "jsx", "mjs"]) addFile(`src/${stem}.${ext}`);
  for (const entry of readdirSafe(base)) {
    if (!/^vite\.config\./.test(entry)) continue;
    for (const m of readTextSafe(path.join(base, entry)).matchAll(/["'`]([^"'`\n]+)["'`]/g)) addFile(m[1]);
  }
  return entries;
}

const JS_SOURCE = /\.(?:[cm]?[jt]s|[jt]sx|vue|svelte)$/;
const IMPORT_SPEC = /(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*|\bnew\s+URL\s*\(\s*)["']([^"']+)["']/g;
const RESOLVE_EXT = [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".vue", ".svelte", ".json"];

function frontendImportGraph(base) {
  const seen = new Set();
  const queue = [...frontendEntryFiles(base)];
  const exists = (file) => { try { return lstatSync(file).isFile(); } catch { return false; } };
  while (queue.length && seen.size < 20000) {
    const file = queue.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    for (const m of readTextSafe(file).matchAll(IMPORT_SPEC)) {
      if (!m[1].startsWith(".")) continue;
      const target = path.resolve(path.dirname(file), m[1].replace(/[?#].*$/, ""));
      const stripped = target.replace(/\.(?:[cm]?js|jsx)$/, "");
      const found = [target, ...RESOLVE_EXT.map((e) => target + e), ...RESOLVE_EXT.map((e) => stripped + e), ...RESOLVE_EXT.map((e) => path.join(target, `index${e}`))].find(exists);
      if (found && within(base, found) && !seen.has(found)) queue.push(found);
    }
  }
  return seen;
}
function readdirSafe(dir) { try { return readdirSync(dir); } catch { return []; } }

export function validateNonShipped({ root, treeText, nonShipped, recipeCommands = [] }) {
  const findings = [];
  const roots = [];
  const bad = (label, why) => findings.push({ layer: "inventory", rule: "inventory-invalid", file: `releaseSwitches.nonShipped${label}`, reason: `inventory-invalid: releaseSwitches.nonShipped${label}: ${why}` });
  if (nonShipped === undefined) return { findings, roots };
  if (!Array.isArray(nonShipped)) { bad("", "must be an array of { dir, reason }"); return { findings, roots }; }
  const base = path.resolve(root);
  const crates = localCrateDirsFromTree(treeText, base).map((dir) => (dir === base ? path.join(base, "src") : dir));
  const protectedDirs = [path.join(base, "src-tauri"), ...crates];
  try {
    const conf = JSON.parse(readFileSync(path.join(base, "src-tauri", "tauri.conf.json"), "utf8")).build ?? {};
    const dist = conf.frontendDist ?? conf.distDir;
    if (typeof dist === "string" && !/^[a-z][a-z0-9+.-]*:\/\//i.test(dist)) protectedDirs.push(path.resolve(base, "src-tauri", dist));
  } catch {  }
  const pkg = readJsonSafe(path.join(base, "package.json"));
  const frontend = pkg ? rootFrontendDirs(base) : { dirs: new Set(), typeChecked: new Set() };
  const frontendDirs = frontend.dirs;
  let importGraph;
  const buildScriptDirs = [...new Set([base, path.join(base, "src-tauri"), ...localCrateDirsFromTree(treeText, base)])];
  const buildScripts = buildScriptRefs(buildScriptDirs);
  const scripts = pkg?.scripts && typeof pkg.scripts === "object" ? pkg.scripts : {};
  const hookObj = readJsonSafe(path.join(base, "src-tauri", "tauri.conf.json"))?.build ?? {};
  const commands = [
    ...BUILD_HOOKS.map((k) => hookObj[k]).map((v) => (v && typeof v === "object" ? v.script : v)).filter((v) => typeof v === "string"),
    ...Object.entries(scripts).filter(([name, v]) => /^build/.test(name) && typeof v === "string").map(([, v]) => v),
    ...(Array.isArray(recipeCommands) ? recipeCommands : []).map((c) => (Array.isArray(c) ? c.join(" ") : c)).filter((c) => typeof c === "string"),
  ];
  const buildRefs = commandRefs(base, commands, scripts);
  nonShipped.forEach((entry, i) => {
    const label = `[${i}]`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) { bad(label, "must be { dir, reason }"); return; }
    const { dir, reason } = entry;
    if (typeof reason !== "string" || reason.trim() === "") bad(label, "reason is required and must say why the directory never ships");
    if (typeof dir !== "string" || dir.trim() === "") { bad(label, "dir is required"); return; }
    if (path.isAbsolute(dir) || path.win32.isAbsolute(dir)) { bad(label, `dir \`${dir}\` must be relative to the app root, not absolute`); return; }
    const abs = path.resolve(base, dir);
    if (abs === base) { bad(label, `dir \`${dir}\` is the app root itself`); return; }
    if (!within(base, abs)) { bad(label, `dir \`${dir}\` escapes the app root`); return; }
    let st;
    try { st = lstatSync(abs); } catch { bad(label, `dir \`${dir}\` does not exist under the app root`); return; }
    if (st.isSymbolicLink() || !st.isDirectory()) { bad(label, `dir \`${dir}\` must be a real directory`); return; }
    for (const guarded of protectedDirs) {
      if (within(abs, guarded) || within(guarded, abs)) { bad(label, `dir \`${dir}\` overlaps shipped code (${path.relative(base, guarded) || "."}: a local crate of the release cargo tree, src-tauri or the frontend bundle); it cannot be declared non-shipped`); return; }
    }
    if (hasPackageJson(abs)) { bad(label, `dir \`${dir}\` contains a package.json (a possible frontend build input); it cannot be declared non-shipped`); return; }
    if (hasSwiftPackage(abs)) { bad(label, `dir \`${dir}\` contains a Package.swift (a desktop Swift package is compiled code); it cannot be declared non-shipped`); return; }
    for (let up = path.dirname(abs); within(base, up) && up !== base; up = path.dirname(up)) {
      if (existsSync(path.join(up, "Package.swift"))) { bad(label, `dir \`${dir}\` sits inside a Swift package (${path.relative(base, up)}/Package.swift); it cannot be declared non-shipped`); return; }
    }
    const scriptRef = [...buildScripts].find((r) => within(abs, r) || within(r, abs));
    if (scriptRef) { bad(label, `dir \`${dir}\` contains or sits inside a path a Cargo build script compiles or watches (${path.relative(base, scriptRef).split(path.sep).join("/")}: build.rs itself, include!/include_str!/include_bytes!, cc::Build file/include or cargo:rerun-if-changed); it cannot be declared non-shipped`); return; }
    for (let up = path.dirname(abs); within(base, up) && up !== base; up = path.dirname(up)) {
      if (existsSync(path.join(up, "package.json"))) { bad(label, `dir \`${dir}\` sits inside a package (${path.relative(base, up)}/package.json: a possible frontend build input); it cannot be declared non-shipped`); return; }
    }
    const guardedBy = [...frontendDirs].find((g) => within(abs, g) || within(g, abs));
    if (guardedBy) { bad(label, `dir \`${dir}\` overlaps the app's root frontend (${path.relative(base, guardedBy)}: src/, public/ or a directory named by index.html, vite.config or tsconfig); it cannot be declared non-shipped`); return; }
    const typeChecked = [...frontend.typeChecked].find((g) => within(abs, g) || within(g, abs));
    if (typeChecked) {
      importGraph ??= frontendImportGraph(base);
      const reached = [...importGraph].find((file) => within(abs, file));
      if (reached) { bad(label, `dir \`${dir}\` is type-checked by tsconfig.json and the frontend import graph reaches ${path.relative(base, reached).split(path.sep).join("/")}, so a bundle contains it; it cannot be declared non-shipped`); return; }
    }
    const buildRef = [...buildRefs].find((r) => within(abs, r) || within(r, abs));
    if (buildRef) { bad(label, `dir \`${dir}\` contains or sits inside a build-time input (${path.relative(base, buildRef).split(path.sep).join("/")}: named by a tauri.conf.json before*Command or a package.json build script, which runs during the release build); it cannot be declared non-shipped`); return; }
    if (typeof reason === "string" && reason.trim() !== "") roots.push(path.relative(base, abs));
  });
  return { findings, roots: findings.length ? [] : roots };
}

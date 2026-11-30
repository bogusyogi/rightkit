import path from "node:path";
import { createRequire } from "node:module";
import { DEFAULT_TEAM, WINDOWS_SIGNER_SUBJECT } from "./signing-identity.mjs";

export const SIGN_TEAM = DEFAULT_TEAM;
export const SIGN_SUBJECT = WINDOWS_SIGNER_SUBJECT;
export const WINDOWS_TAURI_KIND = "tauri";
export const WINDOWS_SIGNED_KIND = "tauri-authenticode";

let tomlParser;
function parseToml(text) {
  if (tomlParser === undefined) { try { tomlParser = createRequire(import.meta.url)("smol-toml").parse; } catch { tomlParser = null; } }
  if (tomlParser === null) return undefined;
  return tomlParser(text);
}

export class SuiteSigningError extends Error {
  constructor(code, message, details = {}) {
    super(message);
    this.name = "SuiteSigningError";
    this.code = code;
    Object.assign(this, details);
  }
}
const refuse = (code, message, details) => { throw new SuiteSigningError(code, message, details); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const SIGNING_ID = /^[A-Za-z0-9][A-Za-z0-9.-]{0,254}$/;

const base = (program) => path.basename(String(program ?? "").replaceAll("\\", "/")).replace(/\.(exe|cmd|bat)$/i, "").toLowerCase();
const wordText = (word) => (typeof word === "string" ? word : isObject(word) && Object.hasOwn(word, "$json") ? JSON.stringify(word.$json) : JSON.stringify(word));

export function stepWords(step) {
  const own = step?.node !== undefined ? ["node", String(step.node)] : step?.cmd !== undefined ? [String(step.cmd)] : [];
  return [...own, ...(Array.isArray(step?.args) ? step.args.map(wordText) : [])];
}

export function suiteStep(entry, runners = {}) {
  const runner = typeof entry.runner === "string" && isObject(runners[entry.runner]) ? runners[entry.runner] : {};
  return {
    cmd: entry.cmd ?? (entry.node === undefined ? runner.cmd : undefined),
    node: entry.node ?? (entry.cmd === undefined ? runner.node : undefined),
    args: [...(runner.args ?? []), ...(entry.args ?? [])],
    env: { ...(runner.env ?? {}), ...(entry.env ?? {}) },
  };
}

const firstWord = (words) => words.find((word) => !word.startsWith("-") && !word.startsWith("+"));

function cargoTargets(words) {
  const packages = []; const manifests = []; const excluded = [];
  const end = words.indexOf("--");
  (end === -1 ? words : words.slice(0, end)).forEach((word, i) => {
    if (word === "--exclude") { if (words[i + 1] !== undefined) excluded.push(words[i + 1]); return; }
    if (word.startsWith("--exclude=")) { excluded.push(word.slice("--exclude=".length)); return; }
    if (word === "-p" || word === "--package") packages.push(words[i + 1]);
    else if (word.startsWith("--package=")) packages.push(word.slice("--package=".length));
    else if (word === "--manifest-path") manifests.push(words[i + 1]);
    else if (word.startsWith("--manifest-path=")) manifests.push(word.slice("--manifest-path=".length));
  });
  return { packages: packages.filter(Boolean), manifests: manifests.filter(Boolean), excluded: excluded.filter(Boolean) };
}

export function cargoPackageName(text) {
  let inPackage = false;
  for (const line of String(text).split(/\r?\n/)) {
    const table = /^\s*\[([^\]]*)\]\s*(?:#.*)?$/.exec(line);
    if (table) { inPackage = table[1].trim() === "package"; continue; }
    const named = inPackage ? /^\s*name\s*=\s*"([^"]+)"\s*(?:#.*)?$/.exec(line) : null;
    if (named) return named[1];
  }
  return null;
}

export function productTargets({ config = {}, readFile = () => null, devPlatform = null, listFiles = null } = {}) {
  const manifests = new Set(); const packages = new Set(); const dirs = new Map();
  const testsLaunch = new Set(); const testsUnknown = new Set();
  const launchBins = new Map();
  const declaredBins = new Map();
  const tauriPackages = new Set();
  const norm = (p) => path.posix.normalize(String(p).replaceAll("\\", "/"));
  const dirOf = (manifest) => path.posix.dirname(norm(manifest));
  const addPackage = (name, manifest) => {
    packages.add(name);
    if (manifest !== undefined && !dirs.has(name)) dirs.set(name, dirOf(manifest));
    else if (!dirs.has(name)) dirs.set(name, null);
  };
  const workspaceDirs = () => {
    const found = new Map();
    if (typeof listFiles !== "function") return found;
    const globRe = (pattern) => new RegExp(`^${pattern.replace(/[.+^${}()|\\]/g, "\\$&").replaceAll("**", "\u0000").replaceAll("*", "[^/]*").replaceAll("?", "[^/]").replaceAll("\u0000", ".*")}$`);
    const record = (dir, text) => { const name = typeof text === "string" ? cargoPackageName(text) : null; if (name) found.set(name, new Set([...(found.get(name) ?? []), dir])); };
    for (const rootManifest of new Set(["Cargo.toml", ...[...tauriManifests].map(norm)])) {
      const rootText = readFile(rootManifest);
      if (typeof rootText !== "string") continue;
      const rootDir = dirOf(rootManifest);
      const under = (rel) => path.posix.normalize(rootDir === "." ? rel : `${rootDir}/${rel}`);
      record(rootDir, rootText);
      const start = rootText.search(/^\s*\[workspace\]/m);
      if (start < 0) continue;
      const section = rootText.slice(start).replace(/^\s*\[workspace\]/, "").split(/^\s*\[(?!workspace)/m)[0];
      const list = (key) => { const m = new RegExp(`\\b${key}\\s*=\\s*\\[([\\s\\S]*?)\\]`).exec(section); return m ? [...m[1].matchAll(/"([^"]+)"/g)].map((item) => item[1]) : []; };
      const excluded = list("exclude").map((item) => globRe(under(item)));
      for (const member of list("members")) {
        const pattern = under(member);
        if (!/[*?]/.test(pattern)) { if (!excluded.some((re) => re.test(pattern))) record(pattern, readFile(`${pattern}/Cargo.toml`)); continue; }
        const prefix = pattern.split("/").slice(0, pattern.split("/").findIndex((part) => /[*?]/.test(part))).join("/");
        const listed = listFiles(prefix || ".");
        if (!Array.isArray(listed)) continue;
        const re = globRe(pattern);
        for (const file of listed) {
          if (path.posix.basename(file) !== "Cargo.toml") continue;
          const dir = path.posix.dirname(file);
          if (re.test(dir) && !excluded.some((ex) => ex.test(dir))) record(dir, readFile(file));
        }
      }
    }
    return found;
  };
  const finish = () => {
    if ([...packages].some((name) => (dirs.get(name) ?? null) === null)) {
      const located = workspaceDirs();
      for (const name of packages) {
        if ((dirs.get(name) ?? null) !== null) continue;
        const hits = located.get(name);
        if (hits && hits.size === 1) dirs.set(name, [...hits][0]);
      }
    }
    for (const name of packages) {
      const dir = dirs.get(name) ?? null;
      const at = (rel) => (dir === "." ? rel : `${dir}/${rel}`);
      const files = dir !== null && typeof listFiles === "function" ? listFiles(at("tests")) : null;
      if (!Array.isArray(files)) { testsUnknown.add(name); continue; }
      const manifestText = readFile(at("Cargo.toml"));
      let manifest = null;
      if (typeof manifestText === "string") {
        try { manifest = parseToml(manifestText) ?? null; } catch { testsUnknown.add(name); continue; }
        if (manifest === null && /\[\[\s*test\s*\]\]|\btest\s*=\s*\[/.test(manifestText)) { testsUnknown.add(name); continue; }
      }
      const sources = new Set(files.filter((item) => /\.rs$/.test(item)));
      for (const entry of Array.isArray(manifest?.test) ? manifest.test : []) if (typeof entry?.path === "string") sources.add(norm(at(entry.path)));
      const bins = new Set();
      for (const file of sources) {
        const text = readFile(file);
        if (typeof text !== "string") { testsUnknown.add(name); continue; }
        if (!/CARGO_BIN_EXE_/.test(text)) continue;
        testsLaunch.add(name);
        const named = [...text.matchAll(/CARGO_BIN_EXE_([A-Za-z0-9_-]+)/g)].map((m) => m[1]);
        for (const bin of named.length ? named : ["*"]) bins.add(bin);
      }
      if (bins.size) launchBins.set(name, bins);
      if (manifest === null) { declaredBins.set(name, null); continue; }
      const declared = new Set();
      for (const entry of Array.isArray(manifest.bin) ? manifest.bin : []) if (typeof entry?.name === "string") declared.add(entry.name);
      if (typeof readFile(at("src/main.rs")) === "string") declared.add(typeof manifest.package?.name === "string" ? manifest.package.name : name);
      const srcBin = listFiles(at("src/bin"));
      if (Array.isArray(srcBin)) for (const file of srcBin) { const rel = file.slice(at("src/bin").length + 1).split("/"); if (/\.rs$/.test(file) && (rel.length === 1 || rel[1] === "main.rs")) declared.add(rel[0].replace(/\.rs$/, "")); }
      declaredBins.set(name, declared);
    }
    return { packages, manifests, dirs, testsLaunch, testsUnknown, launchBins, declaredBins, tauriPackages };
  };
  const installs = Object.entries(config?.development?.targets ?? {}).filter(([name]) => devPlatform === null || name === devPlatform).map(([, target]) => target?.install).filter(isObject);
  const tauriManifests = new Set([...installs.map((install) => install.manifestPath).filter((p) => typeof p === "string"), "src-tauri/Cargo.toml"]);
  for (const manifest of tauriManifests) {
    manifests.add(norm(manifest));
    const text = readFile(manifest);
    const name = typeof text === "string" ? cargoPackageName(text) : null;
    if (name) { addPackage(name, manifest); tauriPackages.add(name); }
  }
  const sidecars = Array.isArray(config?.sidecars?.sidecars) ? config.sidecars.sidecars : Array.isArray(config?.sidecars) ? config.sidecars : [];
  for (const sidecar of sidecars) {
    if (!isObject(sidecar)) continue;
    const hasManifest = typeof sidecar.manifestPath === "string";
    if (hasManifest) manifests.add(norm(sidecar.manifestPath));
    if (typeof sidecar.package === "string") addPackage(sidecar.package, hasManifest ? sidecar.manifestPath : undefined);
    else if (hasManifest) {
      const text = readFile(sidecar.manifestPath);
      const name = typeof text === "string" ? cargoPackageName(text) : null;
      if (name) addPackage(name, sidecar.manifestPath);
    }
  }
  return finish();
}

const CARGO_BUILD_VERBS = new Set(["build", "b", "rustc", "install", "run", "r"]);
const CARGO_TEST_VERBS = new Set(["test", "t", "bench"]);
function flagValues(words, flag) {
  const end = words.indexOf("--");
  const own = end < 0 ? words : words.slice(0, end);
  const values = [];
  own.forEach((word, i) => { if (word === flag) { if (own[i + 1] !== undefined) values.push(own[i + 1]); } else if (word.startsWith(`${flag}=`)) values.push(word.slice(flag.length + 1)); });
  return values;
}
function cargoSelectors(words) {
  const end = words.indexOf("--");
  return new Set((end < 0 ? words : words.slice(0, end)).map((word) => word.replace(/=.*$/, "")).filter((word) => ["--lib", "--bin", "--bins", "--test", "--tests", "--example", "--examples", "--bench", "--benches", "--all-targets", "--doc"].includes(word)));
}

export function classifyStepArtifacts(step, targets = { packages: new Set(), manifests: new Set() }) {
  const out = { product: false, launches: false, unknown: [], packages: new Set(), buildsAny: false, launchBins: new Map(), layout: null };
  const words = stepWords(step);
  if (!words.length) return out;
  const program = base(words[0]);
  const rest = words.slice(1);
  const isTauriWord = (word) => word === "tauri" || base(word) === "cargo-tauri" || /(^|\/)tauri\.js$/.test(String(word).replaceAll("\\", "/"));
  const tauriAt = rest.findIndex(isTauriWord);
  if (program === "cargo-tauri" || tauriAt >= 0) {
    const after = program === "cargo-tauri" ? rest : rest.slice(tauriAt + 1);
    const command = firstWord(after);
    if (command === "build" || command === "bundle") return { ...out, product: true, packages: new Set(targets.tauriPackages ?? []), layout: stepLayout(after, { tauri: true }) };
  }
  const cargoWords = program === "rustright" && base(rest[0]) === "cargo" ? rest.slice(1) : program === "cargo" ? rest : null;
  if (!cargoWords) return out;
  const command = firstWord(cargoWords);
  out.layout = stepLayout(cargoWords, { command });
  const building = CARGO_BUILD_VERBS.has(command);
  const testing = CARGO_TEST_VERBS.has(command);
  if (!building && !testing) return out;
  const named = cargoTargets(cargoWords);
  const norm = (p) => path.posix.normalize(String(p).replaceAll("\\", "/"));
  const all = !named.packages.length && !named.manifests.length;
  const selected = new Set();
  if (all) for (const name of targets.packages) selected.add(name);
  else {
    for (const name of named.packages) if (targets.packages.has(name)) selected.add(name);
    for (const manifest of named.manifests) {
      if (!targets.manifests.has(norm(manifest))) continue;
      const hit = [...(targets.dirs ?? new Map())].find(([, dir]) => dir !== null && norm(manifest) === (dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`));
      if (hit) selected.add(hit[0]); else out.unknown.push(`${manifest} (a product manifest whose package is not known)`);
    }
  }
  for (const name of named.excluded) selected.delete(name);
  const selectors = cargoSelectors(cargoWords);
  const none = selectors.size === 0;
  if (building) {
    const bins = none || selectors.has("--bin") || selectors.has("--bins") || selectors.has("--all-targets");
    if (bins && (selected.size > 0 || (all && targets.packages.size === 0))) {
      out.product = true;
      for (const name of selected) out.packages.add(name);
      if (selected.size === 0) out.buildsAny = true;
      if (command === "run" || command === "r") {
        out.launches = true;
        const named = flagValues(cargoWords, "--bin");
        for (const name of selected) out.launchBins.set(name, new Set(named.length ? named : [name]));
      }
    }
    return out;
  }
  const integration = none || selectors.has("--test") || selectors.has("--tests") || selectors.has("--all-targets");
  if (!integration) return out;
  const ownWords = cargoWords.indexOf("--") < 0 ? cargoWords : cargoWords.slice(0, cargoWords.indexOf("--"));
  const compileOnly = ownWords.includes("--no-run");
  for (const name of selected) {
    if (targets.testsUnknown?.has(name)) out.unknown.push(`${name}'s integration tests cannot be read, so it cannot be shown they never launch its bin`);
    else if (targets.testsLaunch?.has(name) && compileOnly) {
      out.product = true;
      out.packages.add(name);
    } else if (targets.testsLaunch?.has(name)) {
      out.launches = true;
      out.packages.add(name);
      const bins = targets.launchBins?.get(name);
      out.launchBins.set(name, bins?.size ? new Set(bins) : new Set(["*"]));
    }
  }
  return out;
}

function stepLayout(words, { command, tauri = false } = {}) {
  const end = words.indexOf("--");
  const own = end < 0 ? words : words.slice(0, end);
  const target = flagValues(words, "--target")[0] ?? (tauri ? flagValues(words, "-t")[0] : undefined) ?? null;
  let profile;
  if (tauri) profile = own.includes("--debug") ? "debug" : "release";
  else profile = flagValues(words, "--profile")[0] ?? (own.includes("--release") || own.includes("-r") ? "release" : command === "bench" ? "bench" : "dev");
  const dir = profile === "dev" || profile === "test" ? "debug" : profile === "bench" ? "release" : profile;
  return { target, dir };
}

function signPathNames(file, layout, bin) {
  const segments = String(file).replaceAll("\\", "/").split("/");
  const expected = layout.target ? [layout.target, layout.dir] : [layout.dir];
  if (segments.length !== expected.length + 1) return false;
  return expected.every((segment, i) => segments[i] === segment) && segments[segments.length - 1].replace(/\.exe$/i, "") === bin;
}

export const RAW_TARGET_LAUNCH = "launches a product bin Cargo resolves inside the build's target directory (cargo run, or an integration test using CARGO_BIN_EXE_): the signer signs a copy elsewhere and nothing redirects Cargo or a compile-time literal to it, so the bytes that run are never the signed ones. Product bins run only from the installed, signed build (GATE-CONTRACT GC-A07)";

export function uncoveredLaunchBins(launch, signs, classOf, declaredBins = () => null) {
  const missing = [];
  const same = (x, y) => x.target === y.target && x.dir === y.dir;
  const covers = (pkg, bin) => signs.some((sign) => sign.files.some((file) => {
    const built = classOf(file.from);
    return Boolean(built) && built.product && (built.buildsAny || built.packages.has(pkg)) && built.layout && launch.layout && same(built.layout, launch.layout) && signPathNames(file.path, built.layout, bin);
  }));
  for (const [pkg, bins] of launch.launchBins) {
    for (const bin of bins) {
      if (bin !== "*") { if (!covers(pkg, bin)) missing.push(`${pkg}:${bin}`); continue; }
      const declared = declaredBins(pkg);
      if (!declared || declared.size === 0) { missing.push(`${pkg}:<a bin of ${pkg}: its declared bins cannot be read>`); continue; }
      for (const each of declared) if (!covers(pkg, each)) missing.push(`${pkg}:${each} (the launched bin's name is not literal, so every bin of ${pkg} must be signed)`);
    }
  }
  return missing;
}

export function isProductBuildStep(step, targets = { packages: new Set(), manifests: new Set() }) {
  const found = classifyStepArtifacts(step, targets);
  return found.product || found.launches || found.unknown.length > 0;
}

export function adHocReason(step) {
  const words = stepWords(step);
  const named = words.find((word) => /RIGHTKIT_DEV_SIGNING/.test(word));
  if (named !== undefined) return `${JSON.stringify(named)} names RIGHTKIT_DEV_SIGNING`;
  if (isObject(step?.env) && Object.keys(step.env).some((key) => key === "RIGHTKIT_DEV_SIGNING")) return "its env sets RIGHTKIT_DEV_SIGNING (ad hoc signing)";
  return null;
}

export function tauriConfigValues(step) {
  const words = stepWords(step);
  const values = [];
  words.forEach((word, i) => {
    if (word === "--config" || word === "-c") { if (words[i + 1] !== undefined) values.push(words[i + 1]); }
    else if (word.startsWith("--config=")) values.push(word.slice("--config=".length));
  });
  return values;
}

const setsIdentifier = (value) => isObject(value) && Object.hasOwn(value, "identifier");

export function identifierOverrideReason(step, readFile = () => null) {
  for (const value of tauriConfigValues(step)) {
    const text = String(value).trim();
    let parsed;
    if (text.startsWith("{")) {
      try { parsed = JSON.parse(text); } catch { return `a --config value is JSON that does not parse, so it cannot be shown not to set the identifier: ${text.slice(0, 60)}`; }
    } else {
      const body = readFile(text);
      if (typeof body !== "string") return `the --config file ${JSON.stringify(text)} cannot be read, so it cannot be shown not to set the identifier`;
      try { parsed = JSON.parse(body); } catch { return `the --config file ${JSON.stringify(text)} is not JSON, so it cannot be shown not to set the identifier`; }
    }
    if (setsIdentifier(parsed)) return `a --config sets the bundle identifier (${JSON.stringify(parsed.identifier)}); a dev or test build carries the product's one identifier`;
  }
  return null;
}

export function productIdentifier(options) { return productIdentity(options).identifier; }

export function productIdentity({ readFile, manifestPath = "src-tauri/Cargo.toml" }) {
  const dir = path.posix.dirname(String(manifestPath).replaceAll("\\", "/"));
  const at = (name) => (dir === "." ? name : `${dir}/${name}`);
  const text = readFile(at("tauri.conf.json"));
  if (typeof text !== "string") refuse("SIGN_IDENTIFIER_UNREADABLE", `${at("tauri.conf.json")} cannot be read: the product's identifier is derived from it`);
  let identifier; let mainBinaryName = null;
  try { const parsed = JSON.parse(text); identifier = parsed.identifier; if (typeof parsed.mainBinaryName === "string" && parsed.mainBinaryName.trim()) mainBinaryName = parsed.mainBinaryName.trim(); } catch { refuse("SIGN_IDENTIFIER_UNREADABLE", `${at("tauri.conf.json")} is not JSON`); }
  if (typeof identifier !== "string" || !SIGNING_ID.test(identifier)) refuse("SIGN_IDENTIFIER_UNREADABLE", `${at("tauri.conf.json")} has no usable identifier (letters, digits, '.' and '-'): ${JSON.stringify(identifier)}`);
  for (const name of ["tauri.macos.conf.json", "tauri.windows.conf.json", "tauri.linux.conf.json"]) {
    const platform = readFile(at(name));
    if (typeof platform !== "string") continue;
    let other;
    try { other = JSON.parse(platform)?.identifier; } catch { refuse("SIGN_IDENTIFIER_UNREADABLE", `${at(name)} is not JSON`); }
    if (other !== undefined && other !== identifier) refuse("SIGN_IDENTIFIER_OVERRIDE", `${at(name)} sets identifier ${JSON.stringify(other)}, not the product's ${JSON.stringify(identifier)}`);
  }
  return { identifier, mainBinaryName };
}

export function assertBundleIdMatches(config, identifier) {
  const bundleId = config?.development?.targets?.mac?.install?.bundleId;
  if (bundleId !== undefined && bundleId !== identifier) refuse("SIGN_IDENTIFIER_MISMATCH", `development.targets.mac.install.bundleId ${JSON.stringify(bundleId)} differs from the tauri.conf.json identifier ${JSON.stringify(identifier)}; one id per product, derived from tauri.conf.json`);
}

export const SIGNING_REFUSAL_CODES = Object.freeze(["RK_SUITE_UNSIGNED_BUILD", "RK_SUITE_ADHOC_SIGNING", "RK_SUITE_IDENTIFIER_OVERRIDE", "RK_SUITE_IDENTIFIER_MISMATCH", "RK_DEV_WIN_UNSIGNED_INSTALL", "RK_DEV_UNSIGNED_INSTALL", "RK_SUITE_UNCLASSIFIED_ARTIFACT", "RK_SUITE_LAUNCH_UNBOUND"]);

export const signingRefusalHost = (platform, env = {}) => (platform === "darwin" || platform === "win32") && !(env.GITHUB_ACTIONS === "true" && env.CI === "true" && env.RUNNER_ENVIRONMENT === "github-hosted");

export function suiteSigningRefusals({ config, platform, env = {}, to, devPlatform = null, buildOnly = false, readFile = () => null, listFiles = null }) {
  if (!signingRefusalHost(platform, env) || !isObject(config)) return [];
  const out = [];
  const add = (code, message) => out.push({ code, message });
  const hostDev = platform === "win32" ? "win" : "mac";
  const dev = devPlatform ?? hostDev;
  const targets = productTargets({ config, readFile, devPlatform: null, listFiles });
  const runners = isObject(config.tests?.runners) ? config.tests.runners : {};
  const suites = Array.isArray(config.tests?.suites) ? config.tests.suites.filter(isObject) : [];
  const judged = to === "dev" ? [] : suites;
  const signs = [];
  const classified = new Map();
  judged.forEach((entry, index) => {
    if (entry.sign !== undefined) {
      const files = Array.isArray(entry.sign?.files) ? entry.sign.files.filter(isObject) : [];
      signs.push({ index, from: new Set(files.map((file) => file.from)), files });
    } else classified.set(entry.name, { index, found: classifyStepArtifacts(suiteStep(entry, runners), targets) });
  });
  judged.forEach((entry, index) => {
    if (entry.sign !== undefined) return;
    const step = suiteStep(entry, runners);
    const label = `tests.suites[${index}] (${entry.name ?? "?"})`;
    const adhoc = adHocReason(step);
    if (adhoc) add("RK_SUITE_ADHOC_SIGNING", `${label}: ${adhoc}; a ${platform === "darwin" ? "Mac" : "Dell"} build is signed with the product's one identity (Developer ID, team ${SIGN_TEAM}; Azure Artifact Signing ${SIGN_SUBJECT}), never ad hoc`);
    const artifacts = classifyStepArtifacts(step, targets);
    for (const why of artifacts.unknown) add("RK_SUITE_UNCLASSIFIED_ARTIFACT", `${label}: ${why}; an artifact that cannot be classified as product or harness is refused before it runs`);
    if (artifacts.launches) {
      const earlier = signs.filter((sign) => sign.index < index);
      if (!earlier.length) add("RK_SUITE_UNSIGNED_BUILD", `${label} launches a product bin (cargo run, or an integration test that uses CARGO_BIN_EXE_) and no earlier sign step signs one; products are signed before any launch`);
      else {
        const missing = uncoveredLaunchBins(artifacts, earlier, (from) => { const built = classified.get(from); return built && built.index < index ? built.found : null; }, (pkg) => targets.declaredBins.get(pkg) ?? null);
        if (!missing.length) add("RK_SUITE_LAUNCH_UNBOUND", `${label}: ${RAW_TARGET_LAUNCH}`);
        if (missing.length) add("RK_SUITE_LAUNCH_UNBOUND", `${label} launches ${missing.join(", ")} and no earlier sign step names it: a sign.files entry { from: <the suite that builds it>, path: <triple>/<profile>/<bin>[.exe] } must cover the executable the suite launches`);
      }
    }
    if (artifacts.product || artifacts.launches) {
      const override = identifierOverrideReason(step, readFile);
      if (override) add("RK_SUITE_IDENTIFIER_OVERRIDE", `${label}: ${override}`);
    }
    if (artifacts.product) {
      if (!signs.some((sign) => sign.index > index && sign.from.has(entry.name))) add("RK_SUITE_UNSIGNED_BUILD", `${label} builds a product and no later { sign: { files: [{ from: ${JSON.stringify(entry.name)}, path }] } } step names it; a ${platform === "darwin" ? "Mac" : "Dell"} test build is signed with the product's one identity before anything runs it`);
    }
  });
  const target = config.development?.targets?.[dev];
  if (target && (to === "dev" || to === undefined || to === null)) {
    const install = isObject(target.install) ? target.install : {};
    (Array.isArray(target.build) ? target.build : []).forEach((step, index) => {
      if (!isObject(step)) return;
      const label = `development.targets.${dev}.build[${index}]`;
      const adhoc = adHocReason(step);
      if (adhoc) add("RK_SUITE_ADHOC_SIGNING", `${label}: ${adhoc}`);
      const override = isProductBuildStep(step, targets) ? identifierOverrideReason(step, readFile) : null;
      if (override) add("RK_SUITE_IDENTIFIER_OVERRIDE", `${label}: ${override}`);
    });
    if (dev === "mac" || dev === "win") {
      if (!install.kind || install.kind === "command" || install.kind === "portable") add("RK_DEV_UNSIGNED_INSTALL", `development.targets.${dev}.install ${install.kind ? `kind ${JSON.stringify(install.kind)}` : "is missing"}: it leaves the product binary unsigned; use a signed install kind (${dev === "win" ? `"${WINDOWS_SIGNED_KIND}"` : '"tauri-devid"'})`);
      if (buildOnly) add("RK_DEV_UNSIGNED_INSTALL", `--build-only on development.targets.${dev} builds the product and signs nothing; a ${platform === "darwin" ? "Mac" : "Dell"} dev build is signed with the product's one identity`);
      if (Array.isArray(target.stage) && target.stage.length) add("RK_DEV_UNSIGNED_INSTALL", `development.targets.${dev}.stage copies the raw, unsigned build to the staged path QA runs from; a ${platform === "darwin" ? "Mac" : "Dell"} dev build stages no product binary`);
    }
    if (install.signing !== undefined) add("RK_SUITE_ADHOC_SIGNING", `development.targets.${dev}.install.signing ${JSON.stringify(install.signing)} asks for ad hoc signing; a ${platform === "darwin" ? "Mac" : "Dell"} dev build is signed with the product's one identity`);
    if (dev === "win" && install.kind === WINDOWS_TAURI_KIND) add("RK_DEV_WIN_UNSIGNED_INSTALL", `development.targets.win.install.kind "tauri" installs an unsigned installer; use "${WINDOWS_SIGNED_KIND}" (build --no-bundle, sign the exe, bundle, sign the installer, install)`);
    if (dev === "mac" && install.bundleId !== undefined) {
      try { assertBundleIdMatches(config, productIdentifier({ readFile, manifestPath: install.manifestPath ?? "src-tauri/Cargo.toml" })); }
      catch (error) { if (!(error instanceof SuiteSigningError)) throw error; add("RK_SUITE_IDENTIFIER_MISMATCH", error.message); }
    }
  }
  return out;
}

export function planSigningRefusals({ config, plan, platform, env = {}, readFile = () => null, listFiles = null }) {
  if (!signingRefusalHost(platform, env) || !Array.isArray(plan)) return [];
  const out = [];
  const add = (code, message) => out.push({ code, message });
  const host = platform === "darwin" ? "Mac" : "Dell";
  const targets = productTargets({ config: isObject(config) ? config : {}, readFile, devPlatform: null, listFiles });
  plan.forEach((item, index) => {
    if (item.sign !== undefined && item.sign !== null) return;
    const step = { ...item.step, args: [...(Array.isArray(item.step?.args) ? item.step.args : []), ...(Array.isArray(item.extraArgs) ? item.extraArgs : [])] };
    const label = `the planned step ${index} (${item.name ?? "?"})`;
    const adhoc = adHocReason(step);
    if (adhoc) add("RK_SUITE_ADHOC_SIGNING", `${label}: ${adhoc}; a ${host} build is signed with the product's one identity (Developer ID, team ${SIGN_TEAM}; Azure Artifact Signing ${SIGN_SUBJECT}), never ad hoc`);
    const artifacts = classifyStepArtifacts(step, targets);
    for (const why of artifacts.unknown) add("RK_SUITE_UNCLASSIFIED_ARTIFACT", `${label}: ${why}; an artifact that cannot be classified as product or harness is refused before it runs`);
    if (!artifacts.product && !artifacts.launches) return;
    const override = identifierOverrideReason(step, readFile);
    if (override) add("RK_SUITE_IDENTIFIER_OVERRIDE", `${label}: ${override}`);
    if (artifacts.launches) {
      const earlier = plan.slice(0, index).filter((item2) => item2.sign && Array.isArray(item2.sign.files)).map((item2) => ({ files: item2.sign.files.filter(isObject) }));
      if (!plan.slice(0, index).some((item2) => item2.sign)) add("RK_SUITE_UNSIGNED_BUILD", `${label} launches a product bin (cargo run, or an integration test that uses CARGO_BIN_EXE_) and no earlier sign step of this plan signs one; products are signed before any launch`);
      else {
        const classOf = (from) => {
          const built = plan.slice(0, index).find((item2) => !item2.sign && (item2.name === from || item2.group === from));
          return built ? classifyStepArtifacts({ ...built.step, args: [...(Array.isArray(built.step?.args) ? built.step.args : []), ...(Array.isArray(built.extraArgs) ? built.extraArgs : [])] }, targets) : null;
        };
        const missing = uncoveredLaunchBins(artifacts, earlier, classOf, (pkg) => targets.declaredBins.get(pkg) ?? null);
        if (!missing.length) add("RK_SUITE_LAUNCH_UNBOUND", `${label}: ${RAW_TARGET_LAUNCH}`);
        if (missing.length) add("RK_SUITE_LAUNCH_UNBOUND", `${label} launches ${missing.join(", ")} and no earlier sign step of this plan names it: a sign.files entry { from: <the suite that builds it>, path: <triple>/<profile>/<bin>[.exe] } must cover the executable the suite launches`);
      }
    }
    if (!artifacts.product) return;
    const signed = plan.slice(index + 1).some((later) => later.sign && Array.isArray(later.sign.files) && later.sign.files.some((file) => file.from === item.name || file.from === item.group));
    if (!signed) add("RK_SUITE_UNSIGNED_BUILD", `${label} builds a product and no later sign step of this plan names ${JSON.stringify(item.name)}${item.group && item.group !== item.name ? ` or ${JSON.stringify(item.group)}` : ""}; a ${host} test build is signed with the product's one identity before anything runs it (a runner or passthrough product build cannot be signed: run the planned build and sign suites)`);
  });
  return out;
}

export function assertPlanSigningPolicy({ config, plan, platform = process.platform, env = process.env, readFile = () => null, listFiles = null }) {
  const [first] = planSigningRefusals({ config, plan, platform, env, readFile, listFiles });
  if (first) refuse(first.code, first.message);
}

export function assertSuiteSigningPolicy({ config, platform = process.platform, env = process.env, to, devPlatform = null, buildOnly = false, readFile = () => null, listFiles = null }) {
  const [first] = suiteSigningRefusals({ config, platform, env, to, devPlatform, buildOnly, readFile, listFiles });
  if (first) refuse(first.code, first.message);
}

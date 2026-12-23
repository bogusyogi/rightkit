#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import { createHash } from "node:crypto";
import { cpSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { oneOutput } from "./cross-targets.mjs";
import { defaultRun } from "./stage-sidecar.mjs";
import { spawnSync } from "./background-process.mjs";

export class StageXcframeworkError extends Error {
  constructor(message) { super(message); this.name = "StageXcframeworkError"; this.code = "RK_STAGE_XCFRAMEWORK"; }
}
const fail = (message) => { throw new StageXcframeworkError(message); };

export const XCFRAMEWORK_TARGETS = Object.freeze(["aarch64-apple-ios", "aarch64-apple-ios-sim", "x86_64-apple-ios"]);

function checkTargets(targets) {
  if (!targets.length) fail("--targets is required (for example aarch64-apple-ios,aarch64-apple-ios-sim)");
  const bad = targets.filter((target) => !XCFRAMEWORK_TARGETS.includes(target));
  if (bad.length) fail(`unsupported target(s) ${bad.join(", ")} (allowed: ${XCFRAMEWORK_TARGETS.join(", ")})`);
  if (new Set(targets).size !== targets.length) fail("--targets lists a target twice");
  if (targets.includes("aarch64-apple-ios-sim") && targets.includes("x86_64-apple-ios")) fail("aarch64-apple-ios-sim and x86_64-apple-ios are both simulator slices; an xcframework holds one simulator library (lipo them first)");
}

export function parseStageXcframeworkArgs(argv) {
  const opts = { crate: null, targets: [], headers: null, out: null, package: null, features: null, symbols: [], sources: [], check: false };
  const list = (value) => value.split(",").map((item) => item.trim()).filter(Boolean);
  const given = [];
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    const value = argv[i + 1];
    if (flag === "--check") { opts.check = true; continue; }
    if (!["--config", "--crate", "--targets", "--headers", "--out", "--package", "--features", "--require-symbol", "--source"].includes(flag)) fail(`unknown argument: ${flag}`);
    if (value === undefined || value.startsWith("--")) fail(`${flag} needs a value`);
    i += 1;
    given.push(flag);
    if (flag === "--targets") opts.targets = list(value);
    else if (flag === "--source") opts.sources.push(...list(value));
    else if (flag === "--require-symbol") opts.symbols.push(...list(value));
    else opts[flag.slice(2)] = value;
  }
  if (opts.config) {
    if (given.length !== 1) fail("--config holds every value; only --check goes with it");
    return opts;
  }
  if (opts.check) {
    if (!opts.out || !/\.xcframework$/.test(opts.out)) fail("--check needs --out ending in .xcframework");
    if (!opts.sources.length) fail("--check needs --source");
    return opts;
  }
  for (const key of ["crate", "out"]) if (!opts[key]) fail(`--${key} is required`);
  checkTargets(opts.targets);
  if (!/\.xcframework$/.test(opts.out)) fail("--out must end in .xcframework");
  return opts;
}

const CONFIG_KEYS = ["root", "crate", "package", "features", "targets", "out", "headers", "dependencyHeaders", "requireSymbols", "sources", "optionalSources", "receipt", "env"];

export function loadXcframeworkConfig(file, { check = false } = {}) {
  let config;
  try { config = JSON.parse(readFileSync(file, "utf8")); } catch (error) { fail(`cannot read the config ${file}: ${error.message}`); }
  const text = (value) => typeof value === "string" && value.length > 0;
  const object = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
  const texts = (key, value = []) => (Array.isArray(value) && value.every(text) ? value : fail(`config ${key} must be a list of strings`));
  if (!object(config)) fail("config must be a JSON object");
  const unknown = Object.keys(config).filter((key) => !CONFIG_KEYS.includes(key));
  if (unknown.length) fail(`config has unknown key(s) ${unknown.join(", ")}`);
  for (const key of ["crate", "out"]) if (!text(config[key])) fail(`config ${key} is required`);
  if (!/\.xcframework$/.test(config.out)) fail("config out must end in .xcframework");
  const targets = texts("targets", config.targets);
  checkTargets(targets);
  const headers = texts("headers", config.headers);
  const dependencyHeaders = config.dependencyHeaders ?? [];
  if (!Array.isArray(dependencyHeaders) || !dependencyHeaders.every((item) => object(item) && text(item.package) && text(item.file))) fail("config dependencyHeaders must be a list of { package, file }");
  if (!headers.length && !dependencyHeaders.length) fail("config names no header");
  const sources = texts("sources", config.sources);
  if (!sources.length) fail("config sources is required");
  const receipt = config.receipt;
  if (!object(receipt) || !text(receipt.file) || !text(receipt.product) || path.basename(receipt.file) !== receipt.file) fail("config receipt must be { file, product }, file being a name inside the xcframework");
  const env = config.env ?? {};
  if (!object(env) || !Object.values(env).every(text)) fail("config env must map names to strings");
  return {
    check,
    root: path.resolve(path.dirname(path.resolve(file)), config.root ?? "."),
    crate: config.crate,
    package: config.package ?? null,
    features: texts("features", config.features).join(",") || null,
    targets,
    out: config.out,
    headers,
    dependencyHeaders,
    symbols: texts("requireSymbols", config.requireSymbols),
    sources,
    optionalSources: texts("optionalSources", config.optionalSources),
    receipt,
    env,
    configFile: path.resolve(file),
  };
}

export function staticlibFromStream(stdout, manifest, packageName) {
  let found;
  for (const line of String(stdout ?? "").split("\n")) {
    if (!line.startsWith("{")) continue;
    let message;
    try { message = JSON.parse(line); } catch { continue; }
    if (message.reason !== "compiler-artifact" || !(message.target?.kind ?? []).includes("staticlib")) continue;
    if (packageName ? message.target?.name !== packageName.replaceAll("-", "_") && message.target?.name !== packageName : path.resolve(String(message.manifest_path ?? "")) !== path.resolve(manifest)) continue;
    const library = (message.filenames ?? []).find((file) => file.endsWith(".a"));
    if (library) found = library;
  }
  return found;
}

const sha256File = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

function digestTree(dir, prefix = "") {
  const hash = createHash("sha256");
  for (const name of readdirSync(path.join(dir, prefix)).sort()) {
    const relative = prefix ? `${prefix}/${name}` : name;
    const full = path.join(dir, relative);
    if (lstatSync(full).isDirectory()) hash.update(`d ${relative}\n${digestTree(dir, relative)}\n`);
    else hash.update(`f ${relative} ${sha256File(full)}\n`);
  }
  return hash.digest("hex");
}

const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

function bySegment(a, b) {
  const left = a.split("/");
  const right = b.split("/");
  for (let i = 0; i < Math.min(left.length, right.length); i += 1) {
    const order = Buffer.compare(Buffer.from(left[i]), Buffer.from(right[i]));
    if (order) return order;
  }
  return left.length - right.length;
}

function listSources(cwd, sources, { optional = [], order = byText } = {}) {
  const files = [];
  const walk = (full) => {
    if (!lstatSync(full).isDirectory()) return void files.push(full);
    for (const name of readdirSync(full)) walk(path.join(full, name));
  };
  for (const source of [...sources, ...optional]) {
    const full = path.resolve(cwd, source);
    if (existsSync(full)) walk(full);
    else if (!optional.includes(source)) fail(`--source ${source} does not exist`);
  }
  return files.map((file) => [path.relative(cwd, file).split(path.sep).join("/"), file]).sort(([a], [b]) => order(a, b));
}

function hashSources(files) {
  const hash = createHash("sha256");
  const length = (buffer) => { const out = Buffer.alloc(8); out.writeBigUInt64BE(BigInt(buffer.length)); return out; };
  for (const [relative, file] of files) {
    const name = Buffer.from(relative);
    const contents = readFileSync(file);
    hash.update(length(name)).update(name).update(length(contents)).update(contents);
  }
  return hash.digest("hex");
}

export function digestSources(cwd, sources, options) {
  return hashSources(listSources(cwd, sources, options));
}

const receiptSources = (cwd, opts) => listSources(cwd, opts.sources, { optional: opts.optionalSources, order: bySegment });

function checkEmbeddedReceipt(opts, { cwd, log }) {
  const receiptPath = path.join(path.resolve(cwd, opts.out), opts.receipt.file);
  if (!existsSync(receiptPath)) throw new Error(`missing source receipt: ${receiptPath}`);
  let receipt;
  try { receipt = JSON.parse(readFileSync(receiptPath, "utf8")); } catch (error) { throw new Error(`invalid source receipt ${receiptPath}: ${error.message}`); }
  const expected = hashSources(receiptSources(cwd, opts));
  if (receipt?.sourceHash !== expected) fail(`${path.basename(opts.out)} is stale; rebuild it with right-release stage-xcframework --config ${path.relative(cwd, opts.configFile).split(path.sep).join("/")}\nreceipt=${receipt?.sourceHash}\nsource=${expected}`);
  log(`stage-xcframework: ${path.basename(opts.out)} source receipt current: ${expected}`);
  return { sourceSha256: expected };
}

export function checkXcframeworkSources(opts, { cwd = opts.root ?? process.cwd(), log = (line) => console.log(line) } = {}) {
  if (opts.receipt) return checkEmbeddedReceipt(opts, { cwd, log });
  const receiptPath = `${path.resolve(cwd, opts.out)}.receipt.json`;
  let receipt;
  try { receipt = JSON.parse(readFileSync(receiptPath, "utf8")); } catch (error) { fail(`cannot read the receipt ${receiptPath}: ${error.message}`); }
  const expected = digestSources(cwd, opts.sources);
  if (receipt.sourceSha256 !== expected) fail(`${path.basename(opts.out)} is stale: the receipt records ${receipt.sourceSha256 ?? "no source digest"}, the sources are ${expected}; run stage-xcframework again`);
  log(`stage-xcframework: ${path.basename(opts.out)} matches its sources (${expected})`);
  return { sourceSha256: expected };
}

function dependencyHeaderPaths(opts, manifest, crate, { run, env }) {
  if (!opts.dependencyHeaders?.length) return [];
  const listed = run("rustright", ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", opts.targets[0], "--manifest-path", manifest], { cwd: crate, env });
  if (listed?.error || listed?.status !== 0) fail(`cargo metadata failed (${listed?.error?.message ?? `exit ${listed?.status}`})`);
  let packages;
  try { packages = JSON.parse(listed.stdout).packages; } catch (error) { fail(`cargo metadata returned no JSON: ${error.message}`); }
  return opts.dependencyHeaders.map(({ package: name, file }) => {
    const found = packages.find((item) => item.name === name);
    if (!found) fail(`the dependency ${name} is not in cargo metadata`);
    const header = path.join(path.dirname(found.manifest_path), file);
    if (!existsSync(header)) fail(`${name} does not ship ${file} at ${header}`);
    return header;
  });
}

function writeEmbeddedReceipt(opts, out, libraries, { cwd, git, now }) {
  const name = path.basename(libraries[0].source);
  const slices = readdirSync(out).sort().filter((slice) => existsSync(path.join(out, slice, name)));
  if (!slices.length) fail(`the xcframework has no ${name} slices`);
  const files = receiptSources(cwd, opts);
  const revision = git("git", ["-C", cwd, "rev-parse", "HEAD"], { encoding: "utf8", windowsHide: true, shell: false });
  const receipt = {
    schema: 1,
    product: opts.receipt.product,
    sourceHashAlgorithm: "sha256-length-prefixed-relative-path-and-bytes",
    sourceHash: hashSources(files),
    sourceFiles: files.map(([relative]) => relative),
    artifactHashes: Object.fromEntries(slices.map((slice) => [slice, sha256File(path.join(out, slice, name))])),
    gitRevision: revision?.status === 0 ? String(revision.stdout).trim() : null,
    targetDirectory: path.resolve(path.dirname(libraries[0].source), "../.."),
    builtAtUTC: now().toISOString(),
  };
  writeFileSync(path.join(out, opts.receipt.file), `${JSON.stringify(receipt, null, 2)}\n`);
  return receipt;
}

export function stageXcframework(opts, { run = defaultRun, xcodebuild = spawnSync, log = (line) => console.log(line), cwd = opts.root ?? process.cwd(), platform = process.platform, env = process.env, nm = spawnSync, git = spawnSync, now = () => new Date() } = {}) {
  if (platform !== "darwin") fail("stage-xcframework runs on macOS (xcodebuild assembles the xcframework)");
  const crate = path.resolve(cwd, opts.crate);
  const manifest = path.join(crate, "Cargo.toml");
  const headers = opts.receipt || !opts.headers ? null : path.resolve(cwd, opts.headers);
  const out = path.resolve(cwd, opts.out);
  const buildEnv = { ...env };
  for (const [key, value] of Object.entries(opts.env ?? {})) if (!buildEnv[key]) buildEnv[key] = value;
  if (!existsSync(manifest)) fail(`no Cargo.toml in the crate directory ${crate}`);
  if (headers !== null) {
    if (!existsSync(headers) || !lstatSync(headers).isDirectory()) fail(`headers directory not found: ${headers}`);
    if (!readdirSync(headers).length) fail(`headers directory ${headers} is empty`);
  } else if (opts.receipt) {
    for (const header of opts.headers) if (!existsSync(path.resolve(cwd, header))) fail(`header not found: ${header}`);
  }
  const inside = (file) => { const relative = path.relative(path.resolve(cwd), file); return relative !== "" && !relative.startsWith("..") && !path.isAbsolute(relative); };
  if (!inside(out)) fail(`--out ${out} must be inside the working directory`);
  if (opts.receipt) {
    const top = git("git", ["-C", path.dirname(opts.configFile), "rev-parse", "--show-toplevel"], { encoding: "utf8", windowsHide: true, shell: false });
    if (top?.error || top?.status !== 0) fail("the config must be in a git repository");
    const fromTop = path.relative(realpathSync(String(top.stdout).trim()), realpathSync(cwd));
    if (fromTop.split(path.sep)[0] === ".." || path.isAbsolute(fromTop)) fail(`config root ${cwd} leaves the git repository`);
  }
  const sourceSha256 = !opts.receipt && opts.sources?.length ? digestSources(cwd, opts.sources) : undefined;
  const libraries = [];
  for (const target of opts.targets) {
    const args = oneOutput(["cargo", "build", "--locked", "--manifest-path", manifest, ...(opts.package ? ["-p", opts.package] : []), ...(opts.features ? ["--features", opts.features] : []), "--target", target, "--lib", "--message-format=json-render-diagnostics"]);
    log(`stage-xcframework: rustright ${args.join(" ")}`);
    const built = run("rustright", args, { cwd: crate, env: buildEnv });
    if (built?.error || built?.status !== 0) fail(`the build of ${path.basename(crate)} for ${target} failed (${built?.error?.message ?? `exit ${built?.status}`})`);
    const library = staticlibFromStream(built.stdout, manifest, opts.package);
    if (!library || !existsSync(library)) fail(`Cargo reported no staticlib for ${path.basename(crate)} (${target}); set crate-type = ["staticlib"] in its [lib]`);
    if (opts.symbols?.length) {
      const listed = nm("nm", ["-gU", library], { encoding: "utf8", windowsHide: true, shell: false, maxBuffer: 1 << 28 });
      const exported = new Set(String(listed?.stdout ?? "").split("\n").map((line) => line.trim().split(/\s+/).pop()));
      const missing = opts.symbols.filter((symbol) => !exported.has(`_${symbol}`));
      if (missing.length) fail(`${library} does not export ${missing.join(", ")}`);
    }
    libraries.push({ target, source: library, sha256: sha256File(library) });
  }
  const staging = opts.receipt ? mkdtempSync(path.join(os.tmpdir(), "rightkit-xcframework-stage-")) : null;
  try {
    let headerDir = headers;
    let assembled = out;
    if (staging) {
      headerDir = path.join(staging, "Headers");
      mkdirSync(headerDir);
      for (const header of [...opts.headers.map((item) => path.resolve(cwd, item)), ...dependencyHeaderPaths(opts, manifest, crate, { run, env: buildEnv })]) cpSync(header, path.join(headerDir, path.basename(header)));
      assembled = path.join(staging, path.basename(out));
    } else {
      rmSync(out, { recursive: true, force: true });
      mkdirSync(path.dirname(out), { recursive: true });
    }
    const created = xcodebuild("xcodebuild", ["-create-xcframework", ...libraries.flatMap((item) => ["-library", item.source, ...(headerDir ? ["-headers", headerDir] : [])]), "-output", assembled], { encoding: "utf8", windowsHide: true, shell: false });
    if (created?.error || created?.status !== 0) { rmSync(assembled, { recursive: true, force: true }); fail(`xcodebuild -create-xcframework failed (${created?.error?.message ?? `exit ${created?.status}`}): ${String(created?.stderr ?? created?.stdout ?? "").trim()}`); }
    const plist = path.join(assembled, "Info.plist");
    if (!existsSync(plist)) { rmSync(assembled, { recursive: true, force: true }); fail(`xcodebuild reported success but ${plist} does not exist`); }
    let receipt;
    if (staging) {
      receipt = writeEmbeddedReceipt(opts, assembled, libraries, { cwd, git, now });
      rmSync(out, { recursive: true, force: true });
      mkdirSync(path.dirname(out), { recursive: true });
      try { renameSync(assembled, out); } catch (error) {
        if (error.code !== "EXDEV") throw error;
        cpSync(assembled, out, { recursive: true, verbatimSymlinks: true });
      }
      checkEmbeddedReceipt(opts, { cwd, log });
      log(`stage-xcframework: wrote ${out} (${libraries.length} slice(s)) and ${opts.receipt.file}`);
    } else {
      receipt = { schema: 1, crate: path.relative(cwd, crate).split(path.sep).join("/") || ".", targets: libraries.map(({ target, sha256 }) => ({ target, sha256 })), ...(headers ? { headersSha256: digestTree(headers) } : {}), xcframeworkInfoPlistSha256: sha256File(plist), profile: "release", ...(sourceSha256 ? { sourceSha256 } : {}) };
      writeFileSync(`${out}.receipt.json`, `${JSON.stringify(receipt, null, 2)}\n`);
      log(`stage-xcframework: wrote ${out} (${libraries.length} slice(s)) and ${path.basename(out)}.receipt.json`);
    }
    return { out, receipt };
  } finally {
    if (staging) rmSync(staging, { recursive: true, force: true });
  }
}

export function main(argv = process.argv.slice(2)) {
  try {
    let opts = parseStageXcframeworkArgs(argv);
    if (opts.config) opts = loadXcframeworkConfig(opts.config, { check: opts.check });
    if (opts.check) checkXcframeworkSources(opts);
    else stageXcframework(opts);
    return 0;
  } catch (error) {
    console.error(`right-release stage-xcframework: ${error.message}`);
    return error instanceof StageXcframeworkError ? 1 : 2;
  }
}

if (invokedDirectly(import.meta.url)) process.exitCode = main();

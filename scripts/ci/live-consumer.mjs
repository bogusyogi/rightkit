#!/usr/bin/env node
// The check after each batch: the crates and npm packages just published, taken from the public registries the way a consumer takes
// them, and proved to build and to import. Nothing is published, nothing is built from the checkout, and no key is read.
//   CRATES="name@version ..." PACKAGES="name@version ..." SYSTEM=linux|macos|windows  node scripts/ci/live-consumer.mjs
// Reuses: consume.mjs (declaredEntries, skipImportList, npmCliCommand: what a package.json promises and how to run npm),
// packages/release/feature-sets.mjs (the feature rows of ci/gate.config.json, as linux-feature-rows.mjs reads them) and
// check-systems.mjs (hostOf).
// Crates: an empty cargo project in the scratch folder, each crate pinned exactly (=version) from crates.io; never a path or a [patch].
//   All together first. When that fails each crate is checked alone, so the guilty one is named; a missing native library is named as
//   such. Then each feature row of the crate that is not the default one runs alone. A row the check cannot express is left out, named.
// npm: the packages installed exactly into an empty folder with scripts off; then every declared export that is not test-only is imported.
// A version the registry does not show yet is asked for again for up to five minutes, then the row is red with that reason.
// The table (name, version, result, reason) is printed and written to $GITHUB_STEP_SUMMARY. The exit code is 1 when a row is not a pass.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { registerHooks } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { declaredEntries, npmCliCommand, skipImportList } from "./consume.mjs";
import { hostOf } from "./check-systems.mjs";
import { defaultCheckFeatureSets, hostFeatureSets } from "../../packages/release/feature-sets.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const FIVE_MINUTES = 5 * 60_000;
export const THIRTY_SECONDS = 30_000;
const SYSTEMS = ["linux", "macos", "windows"];
const CRATE = /^[A-Za-z][A-Za-z0-9_-]*@[0-9][0-9A-Za-z.+-]*$/;
const PACKAGE = /^(?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*@[0-9][0-9A-Za-z.+-]*$/;
const CARGO_CHECK = ["check", "--color", "never"];
const tail = (text, n = 400) => String(text ?? "").trim().slice(-n);
const row = (kind, name, version, result, reason = "") => ({ kind, name, version, result, reason });

/** "name@version" tokens separated by spaces. Throws naming the first token that is not one, or a name given twice. */
function parseSpecs(text, re, label) {
  const tokens = String(text ?? "").trim().split(/\s+/).filter(Boolean);
  const seen = new Set();
  return tokens.map((token) => {
    if (!re.test(token)) throw new Error(`${label}: ${JSON.stringify(token)} is not name@version`);
    const at = token.lastIndexOf("@");
    const name = token.slice(0, at);
    if (seen.has(name)) throw new Error(`${label}: ${name} is named twice`);
    seen.add(name);
    return { name, version: token.slice(at + 1) };
  });
}

/** The inputs as the workflow passes them. Throws with the reason for the first one that is not as named. */
export function parseInputs({ crates = "", packages = "", system = "linux" } = {}) {
  if (!SYSTEMS.includes(system)) throw new Error(`system must be linux, macos or windows, not ${JSON.stringify(system)}`);
  const parsed = { crates: parseSpecs(crates, CRATE, "crates"), packages: parseSpecs(packages, PACKAGE, "packages"), system };
  if (parsed.crates.length + parsed.packages.length === 0) throw new Error("name at least one crate or npm package");
  return parsed;
}

/** The path of a crate's entry in the crates.io sparse index (cargo's layout). */
export function sparseIndexPath(name) {
  const n = name.toLowerCase();
  if (n.length === 1) return `1/${n}`;
  if (n.length === 2) return `2/${n}`;
  if (n.length === 3) return `3/${n[0]}/${n}`;
  return `${n.slice(0, 2)}/${n.slice(2, 4)}/${n}`;
}

/** The index line of one version: { yanked, features } (every feature name, both syntaxes), or null when the index lacks it. */
export function findVersion(indexText, version) {
  for (const line of String(indexText).split("\n")) {
    if (!line.trim()) continue;
    const entry = JSON.parse(line);
    if (entry.vers === version) return { yanked: entry.yanked === true, features: [...Object.keys(entry.features ?? {}), ...Object.keys(entry.features2 ?? {})] };
  }
  return null;
}

const splitNames = (text) => String(text).split(/[ ,]+/).filter(Boolean);

/** A feature row of the check as a dependency: { features, defaultFeatures, left } where left names each token it cannot express. */
export function featureRow(args, available = []) {
  const out = { features: [], defaultFeatures: true, left: [] };
  for (let i = 0; i < args.length; i += 1) {
    const token = args[i];
    if (token === "--all-features") out.features.push(...available);
    else if (token === "--no-default-features") out.defaultFeatures = false;
    else if (token === "--features") { i += 1; out.features.push(...splitNames(args[i] ?? "")); }
    else if (token.startsWith("--features=")) out.features.push(...splitNames(token.slice("--features=".length)));
    else out.left.push(token);
  }
  out.features = [...new Set(out.features)];
  return out;
}

/** The feature rows a crate gets in the check: the test rows and the check rows of ci/gate.config.json, as linux-feature-rows.mjs reads them. */
export function featureSetsOf(crate, host, config) {
  const entry = config?.rust?.[crate] ?? {};
  const tests = hostFeatureSets(entry, host, "featureSets", crate) ?? [[]];
  const checks = tests.some((set) => set.includes("--all-features")) ? [] : (hostFeatureSets(entry, host, "checkFeatureSets", crate) ?? defaultCheckFeatureSets(entry, crate));
  const sets = new Map();
  for (const set of [...tests, ...checks]) sets.set(JSON.stringify(set), set);
  return [...sets.values()];
}

/** The dependency line of one crate, pinned exactly. */
export function dependencyLine({ name, version, features = [], defaultFeatures = true }) {
  const parts = [`version = "=${version}"`];
  if (!defaultFeatures) parts.push("default-features = false");
  if (features.length) parts.push(`features = [${features.map((f) => JSON.stringify(f)).join(", ")}]`);
  return `${name} = { ${parts.join(", ")} }`;
}

/** The consumer's Cargo.toml: an empty package with its own workspace, and only the pinned crates. */
export function cargoManifest(deps) {
  return [
    "[package]", 'name = "live-consumer"', 'version = "0.0.0"', 'edition = "2021"', "publish = false", "",
    "[workspace]", "", "[dependencies]", ...deps.map(dependencyLine), "",
  ].join("\n");
}

/** Whether a failed cargo check is a native library missing on this machine (named) or anything else (a fault of the crate). */
export function classifyFailure(output) {
  const system = /The system library `([^`]+)` required by crate `([^`]+)` was not found/.exec(output);
  if (system) return { kind: "library", library: system[1], crate: system[2] };
  const pkg = /Package ([^\s]+) was not found in the pkg-config search path/.exec(output);
  if (pkg) return { kind: "library", library: pkg[1] };
  return { kind: "crate" };
}

/** Asks `probe` until it gives a value or `limitMs` has passed, sleeping `intervalMs` between asks. Returns the value or null. */
export async function waitFor({ probe, now = Date.now, sleep, limitMs = FIVE_MINUTES, intervalMs = THIRTY_SECONDS }) {
  const start = now();
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (now() - start >= limitMs) return null;
    await sleep(intervalMs);
  }
}

const JAVASCRIPT = /\.(?:mjs|js|cjs)$/;

/** The size of a file in the installed folder, or null when it is missing or is not a file. */
export function sizeOf(file) {
  try {
    const stat = fs.statSync(file);
    return stat.isFile() ? stat.size : null;
  } catch {
    return null;
  }
}

/**
 * What a package's installed manifest promises for this check. Each non-skipped subpath is one of: a program, whose file is a `bin`
 * target, only read with `node --check` (importing a command runs it and ends the process); a file, whose targets are no JavaScript
 * (css, json), only looked at: it must exist and have content; or an import. `sizeOf(rel)` gives the size of a declared file of the
 * installed folder, or null when it is missing. `problems` names what makes the check red before anything runs.
 */
export function npmSurface(pkg, size) {
  const declared = declaredEntries(pkg);
  const { list: skip, problems: skipProblems } = skipImportList(pkg, declared);
  const bins = new Set(declared.bins);
  const imports = [];
  const files = [];
  const programs = [];
  const skipped = [];
  for (const sub of declared.subpaths) {
    if (skip.includes(sub.subpath)) skipped.push(`${sub.spec} (skipImport)`);
    else if (sub.testConditions !== null) skipped.push(`${sub.spec} (test-only)`);
    else if (sub.runtime.some((file) => bins.has(file))) programs.push(...sub.runtime.filter((file) => bins.has(file)));
    else if (sub.runtime.length > 0 && sub.runtime.every((file) => !JAVASCRIPT.test(file))) files.push(...sub.runtime);
    else imports.push(sub.spec);
  }
  for (const pattern of declared.patterns) skipped.push(`${pattern} (pattern)`);
  const missing = declared.files.filter((file) => size(file) === null);
  const empty = files.filter((file) => size(file) === 0);
  return { missing, empty, imports, files, programs, skipped, problems: skipProblems };
}

/** What makes a package's check red before anything runs: its own problems, then each missing and each empty declared file. */
export function preflightProblems(surface) {
  const problems = [...surface.problems];
  if (surface.missing.length) problems.push(`missing file(s): ${surface.missing.join(", ")}`);
  if (surface.empty.length) problems.push(`empty file(s): ${surface.empty.join(", ")}`);
  return problems;
}

/**
 * The summary of a package's check: what was imported, what was only looked at, what was only read, how many asset files the import
 * check took as assets (when it said so: `assets` is assetsOf's answer), and what was skipped.
 */
export function surfaceSummary(surface, assets = null) {
  const taken = assets === null ? "" : `, ${assets} style sheet or asset file(s) taken as assets`;
  const skipped = surface.skipped.length ? `; not imported: ${surface.skipped.join(", ")}` : "";
  return `${surface.imports.length} export(s) imported, ${surface.files.length} file(s) only looked at, ${surface.programs.length} program(s) only read${taken}${skipped}`;
}

/**
 * The problems of one package's check: the surface's own problems, the lines the import check printed, and each program's `node --check`
 * run ({ file, status, output }). An import check that printed fewer results than exports names the first export without one: that
 * export is the one that ended the process.
 */
export function judgeSurface(surface, output, programRuns = []) {
  const problems = preflightProblems(surface);
  const lines = [];
  for (const text of String(output ?? "").split("\n").filter((line) => line.startsWith("{"))) {
    try {
      lines.push(JSON.parse(text));
    } catch {
      const head = String(output).split("\n").map((line) => line.trim()).filter(Boolean).slice(0, 3).join(" | ").slice(0, 400);
      return [...problems, `the import check printed a line that is not JSON: ${tail(text, 200)}; first lines of its output: ${head}`];
    }
  }
  if (lines.length < surface.imports.length) {
    problems.push(`the import check stopped before ${surface.imports[lines.length]}, the first export without a result (${lines.length} of ${surface.imports.length} printed): ${tail(output)}`);
  }
  for (const line of lines.filter((entry) => !entry.ok)) problems.push(`import of ${line.spec} failed: ${line.error}`);
  for (const run of programRuns) {
    if (run.status !== 0) problems.push(`${run.file} is not valid JavaScript (node --check): ${tail(run.output, 200)}`);
  }
  return problems;
}

/** The files a bundler takes as assets when a module imports them: style sheets, images and fonts. Plain Node has no loader for them. */
export const ASSET = /\.(?:css|scss|sass|less|svg|png|jpe?g|gif|webp|avif|woff2?|ttf|otf|eot)$/i;

/**
 * The module a bundler gives for an asset: an empty module whose default export is "". The file must exist and have content first;
 * a missing or empty one throws, naming it, so the import that needed it is red.
 */
export function assetSource(file) {
  const size = sizeOf(file);
  if (size === null) throw new Error(`asset ${path.basename(file)} is missing`);
  if (size === 0) throw new Error(`asset ${path.basename(file)} is empty`);
  return 'export default "";\n';
}

/**
 * Registers the load hook the import check runs under: an asset file is answered by assetSource, and counted; every other module goes to
 * Node as it is. `register` is node:module's registerHooks, or a stand-in in a test. Returns { count, files } as the imports go on.
 */
export function registerAssetHook(register = registerHooks) {
  const taken = { count: 0, files: [] };
  register({
    load(url, context, nextLoad) {
      if (!url.startsWith("file:")) return nextLoad(url, context);
      const file = fileURLToPath(url);
      if (!ASSET.test(file)) return nextLoad(url, context);
      const source = assetSource(file);
      taken.count += 1;
      taken.files.push(path.basename(file));
      return { format: "module", source, shortCircuit: true };
    },
  });
  return taken;
}

/** The number of files the import check took as assets, from its "assets: N" line; null when the line is not in the output. */
export function assetsOf(output) {
  const found = /^assets: (\d+)\r?$/m.exec(String(output ?? ""));
  return found ? Number(found[1]) : null;
}

/**
 * A module that imports each spec and prints one JSON line per spec: { spec, ok } or { spec, ok: false, error }. Before that it registers
 * the asset hook, so a style sheet a package imports from its own module loads as a bundler would load it; after, it prints "assets: N".
 */
export function importCheckSource(specs) {
  return `import { registerAssetHook } from ${JSON.stringify(import.meta.url)};
const assets = registerAssetHook();
const specs = ${JSON.stringify(specs)};
for (const spec of specs) {
  try {
    await import(spec);
    console.log(JSON.stringify({ spec, ok: true }));
  } catch (error) {
    console.log(JSON.stringify({ spec, ok: false, error: String(error?.message ?? error).split("\\n")[0] }));
  }
}
console.log("assets: " + assets.count);
`;
}

/** The table as Markdown: one line per row, with a pipe in a cell escaped. */
export function renderTable(rows) {
  const cell = (value) => String(value ?? "").replace(/\|/g, "\\|").replace(/\n/g, " ");
  return [
    "| name | version | result | reason |", "| --- | --- | --- | --- |",
    ...rows.map((r) => `| ${cell(r.name)} | ${cell(r.version)} | ${cell(r.result)} | ${cell(r.reason)} |`),
  ].join("\n") + "\n";
}

// ---- the run ----------------------------------------------------------------------------------

/** The result of one failed cargo check: a missing native library is named as one; anything else is the crate's failure. */
function failureOf(output) {
  const kind = classifyFailure(output);
  if (kind.kind === "library") return { result: "missing library", reason: `native library ${kind.library} is missing on this machine: not a fault of the crate` };
  return { result: "fail", reason: `cargo check failed: ${tail(output)}` };
}

function writeProject(deps, relDir, crates) {
  const dir = path.join(deps.scratch, relDir);
  fs.mkdirSync(path.join(dir, "src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "Cargo.toml"), cargoManifest(crates));
  fs.writeFileSync(path.join(dir, "src", "lib.rs"), "");
  fs.copyFileSync(path.join(deps.root, "rust-toolchain.toml"), path.join(dir, "rust-toolchain.toml"));
  return dir;
}

const cargoCheck = (deps, dir) => deps.exec("cargo", CARGO_CHECK, { cwd: dir, env: { ...process.env, CARGO_TARGET_DIR: path.join(deps.scratch, "target") } });

/** A crate's version from the index, asked again until it shows (up to five minutes); null when it never does. */
async function crateRecord(name, version, deps) {
  const response = await deps.fetchText(`https://index.crates.io/${sparseIndexPath(name)}`);
  if (response.status === 404) return null;
  if (response.status !== 200) throw new Error(`the crates.io index answered HTTP ${response.status} for ${name}`);
  return findVersion(response.text, version);
}

async function checkCrates(crates, deps, rows) {
  const host = hostOf(deps.system);
  const found = [];
  for (const { name, version } of crates) {
    let record;
    try {
      record = await waitFor({ probe: () => crateRecord(name, version, deps), now: deps.now, sleep: deps.sleep });
    } catch (error) {
      rows.push(row("crate", name, version, "fail", error.message));
      continue;
    }
    if (!record) rows.push(row("crate", name, version, "fail", "not on crates.io after 5 minutes"));
    else if (record.yanked) rows.push(row("crate", name, version, "fail", "yanked on crates.io"));
    else found.push({ name, version, features: record.features, sets: featureSetsOf(name, host, deps.config) });
  }
  if (!found.length) return;

  // Every crate is checked alone, always: with the set, cargo unifies features and versions across all of them, so a crate can compile
  // there only because a sibling enables a feature it does not declare. A consumer takes one crate, so that is the check. The set is
  // checked together once as well, to show that the crates resolve together. The shared target folder keeps the alone checks cheap.
  const plain = found.map(({ name, version }) => ({ name, version }));
  const together = await cargoCheck(deps, writeProject(deps, "crates/together", plain));
  const defaults = new Map();
  for (const [i, c] of found.entries()) {
    const alone = await cargoCheck(deps, writeProject(deps, `crates/alone-${i}`, [plain[i]]));
    defaults.set(c.name, alone.status === 0 ? { result: "pass", reason: "default features, alone" } : failureOf(alone.output));
  }
  for (const c of found) rows.push(row("crate", c.name, c.version, defaults.get(c.name).result, defaults.get(c.name).reason));
  if (together.status !== 0) rows.push(row("set", "all the crates together", "-", "fail", `the set does not resolve together: ${tail(together.output)}`));

  for (const [i, c] of found.entries()) {
    for (const [j, set] of c.sets.entries()) {
      if (set.length === 0) continue;
      const label = set.join(" ");
      const feature = featureRow(set, c.features);
      if (feature.left.length) {
        rows.push(row("crate", c.name, c.version, "left out", `features ${label}: ${feature.left.join(" ")} is not a row this check runs`));
        continue;
      }
      const dir = writeProject(deps, `crates/row-${i}-${j}`, [{ name: c.name, version: c.version, features: feature.features, defaultFeatures: feature.defaultFeatures }]);
      const run = await cargoCheck(deps, dir);
      if (run.status === 0) rows.push(row("crate", c.name, c.version, "pass", `features ${label}`));
      else {
        const failed = failureOf(run.output);
        // The feature list is the checkout's (ci/gate.config.json on this branch), which may be newer than the published version.
        const note = /does not have the feature/.test(run.output) ? " (the feature list is the checkout's ci/gate.config.json, which may be newer than the published version)" : "";
        rows.push(row("crate", c.name, c.version, failed.result, `features ${label}: ${failed.reason}${note}`));
      }
    }
  }
}

/** A version npm shows, or null while it does not (the registry's 404); anything else is an error. */
async function npmVersion(name, version, deps) {
  const result = await deps.exec(deps.npm.command, [...deps.npm.prefix, "view", `${name}@${version}`, "version"], { cwd: deps.scratch, shell: deps.npm.shell });
  if (result.status === 0 && result.output.trim().split(/\s+/).includes(version)) return true;
  if (/E404|No match found/.test(result.output)) return null;
  throw new Error(`npm view ${name}@${version} failed: ${tail(result.output)}`);
}

async function installInto(deps, dir, packages) {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "live-consumer", version: "0.0.0", private: true }));
  const specs = packages.map((p) => `${p.name}@${p.version}`);
  return deps.exec(deps.npm.command, [...deps.npm.prefix, "install", "--ignore-scripts", "--no-audit", "--no-fund", "--save-exact", ...specs], { cwd: dir, shell: deps.npm.shell });
}

/** The companions a package names as optional, with their ranges: { name: range }. An export that uses one works only where an app has it. */
export function optionalPeers(manifest) {
  return Object.fromEntries(Object.entries(manifest.peerDependencies ?? {}).filter(([name]) => manifest.peerDependenciesMeta?.[name]?.optional === true));
}

/** Adds dependencies to a consumer that is installed already, and installs again. The ranges go through its package.json: a shell would read ">=18 <21". */
export function installMore(deps, dir, more) {
  if (!Object.keys(more).length) return { status: 0, output: "" };
  const file = path.join(dir, "package.json");
  const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  fs.writeFileSync(file, JSON.stringify({ ...manifest, dependencies: { ...more, ...manifest.dependencies } }));
  return deps.exec(deps.npm.command, [...deps.npm.prefix, "install", "--ignore-scripts", "--no-audit", "--no-fund"], { cwd: dir, shell: deps.npm.shell });
}

/** One installed package: its exact version, its declared files, and each export it promises imported. */
async function checkInstalled(p, dir, deps, rows) {
  const pkgDir = path.join(dir, "node_modules", ...p.name.split("/"));
  const manifestPath = path.join(pkgDir, "package.json");
  if (!fs.existsSync(manifestPath)) return rows.push(row("package", p.name, p.version, "fail", "not in the installed folder"));
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  if (manifest.version !== p.version) return rows.push(row("package", p.name, p.version, "fail", `installed ${manifest.version}, not ${p.version}`));
  const surface = npmSurface(manifest, (rel) => sizeOf(path.join(pkgDir, rel)));
  const early = preflightProblems(surface);
  if (early.length) return rows.push(row("package", p.name, p.version, "fail", early.join("; ")));
  const file = path.join(dir, `check-${p.name.replace(/[^A-Za-z0-9]+/g, "-")}.mjs`);
  fs.writeFileSync(file, importCheckSource(surface.imports));
  const run = await deps.exec(process.execPath, [file], { cwd: dir });
  const programRuns = [];
  for (const program of surface.programs) {
    const check = await deps.exec(process.execPath, ["--check", path.join(pkgDir, program)], { cwd: dir });
    programRuns.push({ file: program, status: check.status, output: check.output });
  }
  const problems = judgeSurface(surface, run.output, programRuns);
  if (problems.length) return rows.push(row("package", p.name, p.version, "fail", problems.join("; ")));
  rows.push(row("package", p.name, p.version, "pass", surfaceSummary(surface, assetsOf(run.output))));
}

async function checkPackages(packages, deps, rows) {
  const found = [];
  for (const { name, version } of packages) {
    let shown;
    try {
      shown = await waitFor({ probe: () => npmVersion(name, version, deps), now: deps.now, sleep: deps.sleep });
    } catch (error) {
      rows.push(row("package", name, version, "fail", error.message));
      continue;
    }
    if (!shown) rows.push(row("package", name, version, "fail", "not on npm after 5 minutes"));
    else found.push({ name, version });
  }
  if (!found.length) return;
  const together = path.join(deps.scratch, "npm", "together");
  const set = await installInto(deps, together, found);
  const peersOf = (dir, list) => Object.assign({}, ...list.map((p) => {
    const file = path.join(dir, "node_modules", ...p.name.split("/"), "package.json");
    return fs.existsSync(file) ? optionalPeers(JSON.parse(fs.readFileSync(file, "utf8"))) : {};
  }));
  const setMore = set.status === 0 ? await installMore(deps, together, peersOf(together, found)) : set;
  if (setMore.status === 0) {
    for (const p of found) await checkInstalled(p, together, deps, rows);
    return;
  }
  for (const [i, p] of found.entries()) {
    const dir = path.join(deps.scratch, "npm", `alone-${i}`);
    let alone = await installInto(deps, dir, [p]);
    if (alone.status === 0) alone = await installMore(deps, dir, peersOf(dir, [p]));
    if (alone.status === 0) await checkInstalled(p, dir, deps, rows);
    else rows.push(row("package", p.name, p.version, "fail", `npm install failed: ${tail(alone.output)}`));
  }
}

/**
 * The whole run for parsed inputs. `deps`: root (the checkout), scratch (a folder outside it), config (ci/gate.config.json), system,
 * exec(command, args, { cwd, env, shell }) -> { status, output }, fetchText(url) -> { status, text }, npm ({ command, prefix, shell }),
 * sleep(ms), now(). Returns the rows of the table.
 */
export async function runLive(inputs, deps) {
  const rows = [];
  if (inputs.crates.length) await checkCrates(inputs.crates, deps, rows);
  if (inputs.packages.length) await checkPackages(inputs.packages, deps, rows);
  return rows;
}

/** The real registry read: the crates.io index with a generic agent name. */
export async function realFetchText(url) {
  const response = await fetch(url, { headers: { "user-agent": "live-consumer-check" } });
  return { status: response.status, text: response.status === 200 ? await response.text() : "" };
}

/** Runs a command and returns its status and output (stdout, then stderr). */
export function realExec(command, args, { cwd, env = process.env, shell = false } = {}) {
  const result = spawnSync(command, args, { cwd, env, shell, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  const output = `${result.stdout ?? ""}${result.stderr ?? ""}${result.error ? String(result.error.message) : ""}`;
  return { status: result.status ?? 1, output };
}

/** The command: reads the inputs from the environment, runs the check, prints and summarises the table. Returns true when all pass. */
export async function main(env = process.env, out = (text) => process.stdout.write(text), stand = {}) {
  const inputs = parseInputs({ crates: env.CRATES, packages: env.PACKAGES, system: env.SYSTEM || "linux" });
  const scratch = fs.mkdtempSync(path.join(env.RUNNER_TEMP || os.tmpdir(), "live-consumer-"));
  if (scratch.startsWith(ROOT + path.sep)) throw new Error("the scratch folder is inside the checkout");
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, "ci", "gate.config.json"), "utf8"));
  const deps = {
    root: ROOT, scratch, config, system: inputs.system, exec: realExec, fetchText: realFetchText, npm: npmCliCommand(),
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)), now: Date.now, ...stand,
  };
  const rows = await runLive(inputs, deps);
  const table = renderTable(rows);
  const result = verdict(rows);
  const text = `${table}\n${result.line}\n${result.allLeft.length ? `red: every row of ${result.allLeft.join(", ")} is left out\n` : ""}`;
  out(text);
  if (env.GITHUB_STEP_SUMMARY) fs.appendFileSync(env.GITHUB_STEP_SUMMARY, `## Live consumer check (${inputs.system})\n\n${text}`);
  return result.ok;
}

/**
 * The verdict of the rows: a fail is red; a crate whose every row is left out is red, since nothing of it was checked. The line counts
 * pass, left out and fail apart, so a left-out row is never counted as a pass.
 */
export function verdict(rows) {
  const count = (result) => rows.filter((r) => r.result === result).length;
  const names = [...new Set(rows.filter((r) => r.kind === "crate").map((r) => r.name))];
  const allLeft = names.filter((name) => rows.filter((r) => r.kind === "crate" && r.name === name).every((r) => r.result === "left out"));
  const line = `${count("pass")} pass, ${count("left out")} left out, ${count("fail")} fail`;
  return { ok: count("fail") === 0 && allLeft.length === 0, line, allLeft };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.env).then((ok) => { process.exitCode = ok ? 0 : 1; }, (error) => {
    process.stderr.write(`live-consumer: ${error.message}\n`);
    process.exitCode = 1;
  });
}

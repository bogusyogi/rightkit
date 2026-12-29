import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { pnpmBuildClosureArgs } from "./select.mjs";
import { TEST_COMMAND } from "./test-results.mjs";
import { oneOutput } from "./cross-targets.mjs";
import { checkArgs } from "./cargo-args.mjs";
import { defaultCheckFeatureSets, hostFeatureSets } from "./feature-sets.mjs";

// Pure shard planning for the RightKit CI workflow (.github/workflows/ci.yml): which GitHub Actions jobs a
// push needs, per runner OS, and which gate tokens each job runs. No process. The only file read is a Swift
// package's own swift/<pkg>/Package.swift, for its name and declared Apple platforms (swiftManifest); everything
// else arrives as arguments, so the same functions back scripts/ci/ci-plan.mjs, the gate's `--select` parser and
// scripts/ci/shards.test.mjs.
//
// Rules the plan keeps:
//  - Every crate is its own Cargo workspace with its own Cargo.lock and target directory (crates/<x>); a job that holds several
//    crates runs each one in its own directory.
//  - A crate or package is never split: all of its feature rows (ci/gate.config.json featureSets, the serial
//    rerun, clippy, the checkFeatureSets rows) run in ONE job, so one target directory and one cache entry
//    serve all of them.
//  - Static groups use the full OS catalogue. When a single wave needs several groups per job,
//    the combined Rust job gets a separate cache keyed by its exact members and configuration.
//  - Dependents that only have to keep compiling (`check` in select.mjs) are separate "closure" jobs.
//  - Root suites (node --test suites, the Swift root manifest describe) are one job; each Swift package is one
//    job on the macOS runner.

/** Defaults; ci/shards.json (optional) overrides any key. */
export const DEFAULT_SHARDS = Object.freeze({
  /** Target weight of one Rust job: about one cargo command per point (see rustWeight). A crate at or above it runs alone. */
  rustTargetWeight: 12,
  /** Target number of npm packages in one job (each package is weight 1). */
  npmTargetWeight: 6,
  /** Dependents compiled by one closure job (until closureMaxJobs is reached). */
  closureChunkSize: 10,
  /** Target weight of one closure job: about one cargo check command per point (see closureWeight). Keeps a job inside the 20-minute gate-start limit (G16). */
  closureTargetWeight: 4,
  /** At most this many closure jobs per runner OS: a big dependent set shares jobs rather than paying setup in many. */
  closureMaxJobs: 4,
  /** Units that always get a job of their own: crate names and npm directories. */
  solo: [],
  /** Measured gate minutes of a crate on the slower host, from an empty cache; used as its weight in place of the estimate. */
  rustMinutes: {},
});

export const HOSTS = Object.freeze(["windows", "macos", "linux"]);
// `scans` = the class A deterministic scans (rightkit#888). It is NOT in the default step list: a job runs it only when it
// passes `--steps scans` (ci.yml hygiene). Every other job that runs test or closure must be told by workflow `needs:` that a
// scans job succeeded (RK_SCANS_JOB_RESULT), because those jobs do not install cargo-deny or cargo-audit.
export const STEPS = Object.freeze(["lock", "fmt", "test", "closure"]);
export const KNOWN_STEPS = Object.freeze([...STEPS, "scans"]);
export const SWIFT_ROOT_MANIFEST = "swift/root-manifest";
export const SWIFT_PACKAGES = [
  { id: "swift/RightKitSwift", paths: ["swift/RightKitSwift"] },
  // The repository-root Package.swift is what apps resolve by URL + tag; it reuses swift/RightKitSwift sources by path.
  { id: SWIFT_ROOT_MANIFEST, paths: ["Package.swift", "swift/RightKitSwift"] },
];
/** The package folders that carry tests of their own; the root manifest reuses their sources. */
export const SWIFT_TEST_FOLDERS = SWIFT_PACKAGES.map((entry) => entry.id).filter((id) => id !== SWIFT_ROOT_MANIFEST);
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

/** Package name and declared Apple platforms of a Swift package, parsed from its Package.swift text (nothing is compiled or evaluated). */
export function swiftManifest(dir) {
  const manifest = path.join(REPO_ROOT, dir, "Package.swift");
  if (!fs.existsSync(manifest)) throw new Error(`no Package.swift for ${dir}`);
  const text = fs.readFileSync(manifest, "utf8");
  const name = /Package\(\s*name:\s*"([^"]+)"/.exec(text)?.[1];
  if (!name) throw new Error(`missing package name in ${dir}/Package.swift`);
  const declared = /platforms:\s*\[([^\]]*)\]/.exec(text)?.[1] ?? "";
  return { name, platforms: [...declared.matchAll(/\.(iOS|watchOS)\(/g)].map((match) => match[1]) };
}

/** Generic iOS and watchOS builds a Swift package owes, one per declared platform; undeclared platforms are listed as skipped. Scheme is '<Name>-Package', the SwiftPM package scheme. */
export function swiftXcodebuilds(dir) {
  const { name, platforms } = swiftManifest(dir);
  const builds = [];
  const skipped = [];
  for (const platform of ["iOS", "watchOS"]) {
    if (!platforms.includes(platform)) { skipped.push(platform); continue; }
    builds.push({ platform, args: ["build", "-scheme", `${name}-Package`, "-destination", `generic/platform=${platform}`, "-skipPackagePluginValidation", "CODE_SIGNING_ALLOWED=NO"] });
  }
  return { builds, skipped };
}

/** Lower-case [a-z0-9-] text, safe in an artifact name, a cache key and a job name. */
export function sanitizeId(text) {
  return String(text).toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "x";
}

/**
 * How many cargo commands the gate runs for a crate on a host that applies to it: every test feature set
 * (doubled when the crate also reruns serially), clippy for each set, feature checks & consumer rows. Mirrors rustGate in gate.mjs.
 */
export function rustWeight(entry = {}, platform = process.platform) {
  const featureSets = hostFeatureSets(entry, platform) ?? [[]];
  const tests = featureSets.length * (entry.alsoSerial ? 2 : 1);
  const checkSets = featureSets.some((features) => features.includes("--all-features")) ? [] : (hostFeatureSets(entry, platform, "checkFeatureSets") ?? defaultCheckFeatureSets(entry));
  const docs = new Set([...featureSets, ...checkSets].map((features) => JSON.stringify(features))).size;
  const consumers = (entry.consumerRows ?? []).reduce((count, row) => count + (row.targets?.length || 1), 0);
  return tests + featureSets.length + checkSets.length + docs + consumers;
}

/** A crate's packing weight: its measured minutes (ci/shards.json rustMinutes), else the command estimate. */
const packingWeight = (name, config, settings, platform) => settings.rustMinutes[name] === undefined ? rustWeight(config.rust?.[name], platform) : Math.max(1, Math.ceil(settings.rustMinutes[name]));

/**
 * How many cargo check commands the closure step runs for a dependent (mirrors the closure loop in gate.mjs): the plain check,
 * one per non-empty check feature set, and each consumer row's targets. A dependent with several feature rows costs several builds.
 */
export function closureWeight(entry = {}, platform = process.platform) {
  const checkSets = hostFeatureSets(entry, platform, "checkFeatureSets") ?? defaultCheckFeatureSets(entry);
  const consumers = (entry.consumerRows ?? []).reduce((count, row) => count + (row.targets?.length || 1), 0);
  return 1 + checkSets.filter((features) => features.length).length + consumers;
}

/**
 * Deterministic first-fit-decreasing packing. units: [{ name, weight }]. A unit that is `solo`, or whose weight
 * reaches `target`, gets its own group. Returns groups in creation order: [{ anchor, members, weight }], where
 * `anchor` (the heaviest member, ties by name) names the group, and `members` are sorted by name.
 */
export function groupUnits(units, target, solo = []) {
  const alone = new Set(solo);
  const ordered = [...units].sort((a, b) => b.weight - a.weight || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  const groups = [];
  for (const unit of ordered) {
    const fit = alone.has(unit.name) || unit.weight >= target ? undefined : groups.find((g) => !g.sealed && g.weight + unit.weight <= target);
    if (fit) { fit.members.push(unit.name); fit.weight += unit.weight; continue; }
    groups.push({ anchor: unit.name, members: [unit.name], weight: unit.weight, sealed: alone.has(unit.name) || unit.weight >= target });
  }
  return groups.map(({ anchor, members, weight }) => ({ anchor, members: members.sort(), weight }));
}

const idOfCrate = (name) => sanitizeId(name.replace(/^rightkit-/, ""));
const idOfDir = (dir) => sanitizeId(dir.replace(/^packages\//, ""));

/** Config rows with an `os` list apply only on those hosts (gate.mjs `applies`). */
export const appliesOn = (config, host, name) => { const os = config?.rust?.[name]?.os; return !os || os.includes(host); };

/** Shard config: defaults, then ci/shards.json, validated. */
export function shardsConfig(overrides = {}) {
  const merged = { ...DEFAULT_SHARDS, ...overrides };
  for (const key of ["rustTargetWeight", "npmTargetWeight", "closureChunkSize", "closureTargetWeight", "closureMaxJobs"]) {
    if (!Number.isInteger(merged[key]) || merged[key] < 1) throw new Error(`ci/shards.json: ${key} must be a positive integer`);
  }
  if (!Array.isArray(merged.solo) || merged.solo.some((s) => typeof s !== "string")) throw new Error("ci/shards.json: solo must be a list of crate names and npm directories");
  if (!merged.rustMinutes || typeof merged.rustMinutes !== "object" || Object.values(merged.rustMinutes).some((m) => typeof m !== "number" || !(m >= 0))) throw new Error("ci/shards.json: rustMinutes must map crate names to minutes");
  return merged;
}

/** Merge npm jobs of `jobs` in place, the two with the fewest packages first (ties by id), until `jobs` has at most `cap` entries or fewer than two npm jobs are left. A merged job keeps the first one's id. */
export function fitNpmJobsToWave(jobs, cap) {
  if (!Number.isInteger(cap) || cap < 1) return jobs;
  while (jobs.length > cap) {
    const npm = jobs.filter((job) => job.kind === "npm").sort((a, b) => a.units - b.units || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
    if (npm.length < 2) break;
    const [keep, drop] = npm;
    keep.tokens = `${keep.tokens} ${drop.tokens}`.split(" ").sort().join(" ");
    keep.units += drop.units;
    jobs.splice(jobs.indexOf(drop), 1);
  }
  return jobs;
}

// Assign whole units heaviest first to the lightest bucket. Break ties by name, then bucket index.
function balance(weights, count) {
  const buckets = Array.from({ length: count }, () => ({ members: [], weight: 0 }));
  for (const unit of [...weights].sort((a, b) => b.weight - a.weight || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
    const bucket = buckets.reduce((best, candidate) => (candidate.weight < best.weight ? candidate : best));
    bucket.members.push(unit.name);
    bucket.weight += unit.weight;
  }
  return buckets;
}

// Only after npm consolidation. Preserve solo and heavyweight crates, and never move a crate
// between test and closure. Unchanged jobs keep their original cache identity.
function fitRustJobsToWave(jobs, cap, { label, platform, config, settings }) {
  if (!Number.isInteger(cap) || cap < 1 || jobs.length <= cap) return;
  const candidates = new Map();
  for (const job of jobs.filter((j) => j.kind === "rust")) {
    const names = job.tokens.split(" ").map((token) => token.slice("rust:".length));
    const weights = names.map((name) => packingWeight(name, config, settings, platform));
    if (names.some((name) => settings.solo.includes(name)) || weights.some((w) => w >= settings.rustTargetWeight)) continue;
    candidates.set(job.id, { job, weight: weights.reduce((a, b) => a + b, 0) });
  }
  const slots = cap - (jobs.length - candidates.size);
  if (slots < 1) return; // assertGateStartFits refuses the plan.
  const units = [...candidates].map(([name, { weight }]) => ({ name, weight }));
  for (const { members } of balance(units, slots)) {
    if (members.length < 2) continue;
    const combined = members.map((id) => candidates.get(id).job);
    const tokens = combined.flatMap((job) => job.tokens.split(" ")).sort();
    const inputs = tokens.map((token) => [token, config.rust?.[token.slice("rust:".length)]]);
    const key = createHash("sha256").update(JSON.stringify(inputs)).digest("hex").slice(0, 24);
    for (const job of combined) jobs.splice(jobs.indexOf(job), 1);
    jobs.push({ id: `rust-batch-${key}`, kind: "rust", tokens: tokens.join(" "), units: tokens.length,
      rust: true, swift: false, cacheKey: `rk-${label}-rust-batch-${key}` });
  }
}

/**
 * The jobs one runner OS needs.
 *   host:      "windows" | "macos"
 *   label:     the runner label, used in cache keys and job ids ("windows-2025", "xcode-27")
 *   universe:  { rust: [crate names], npm: [package dirs] }   (every unit, from `gate.mjs --plan --all`)
 *   selection: { rust: { test, check }, npm: { test }, root: [suite ids], swift: [package ids] }   (gate --plan for this host)
 *   config:    ci/gate.config.json
 *   maxJobs:   { shards, closure } the matrix's `max-parallel` in ci.yml (matrixMaxParallel), or absent for no cap. The plan is cut to fit one wave of it:
 *              closure jobs are dealt into at most that many; npm jobs (they have no cache key, so merging two moves no cache) are merged, the two
 *              smallest first, then eligible Rust groups share jobs if necessary. A plan that still
 *              does not fit is left over the cap for gateStartWaveProblem to refuse by name (orthic#36 RK-06; G16).
 * Returns { shards, closure }: arrays of { id, kind, tokens, units, rust, swift, cacheKey } sorted by id.
 */
export function planHost({ host, label, universe, selection, config = {}, shards = DEFAULT_SHARDS, maxJobs = {} }) {
  const settings = shardsConfig(shards);
  const out = [];
  const closure = [];
  const applies = (name) => appliesOn(config, host, name);

  // Rust: static groups over every crate that applies on this host.
  const rustUnits = (universe.rust ?? []).filter(applies).map((name) => ({ name, weight: packingWeight(name, config, settings) }));
  const rustGroups = groupUnits(rustUnits, settings.rustTargetWeight, settings.solo);
  const tested = new Set((selection.rust?.test ?? []).filter(applies));
  for (const group of rustGroups) {
    const members = group.members.filter((name) => tested.has(name));
    if (!members.length) continue;
    const id = `rust-${idOfCrate(group.anchor)}`;
    out.push({ id, kind: "rust", tokens: members.map((n) => `rust:${n}`).join(" "), units: members.length, rust: true, swift: false, cacheKey: `rk-${label}-${id}` });
  }

  // Closure membership changes with the selected dependents. A bucket number alone
  // can restore an unrelated exact hit that rust-cache then never updates.
  const dependents = [...new Set((selection.rust?.check ?? []).filter(applies))].sort();
  if (dependents.some((name) => tested.has(name))) throw new Error(`${host}: a tested crate cannot also run in closure`);
  const platform = host === "macos" ? "darwin" : host === "windows" ? "win32" : process.platform;
  const weighted = dependents.map((name) => ({ name, weight: closureWeight(config.rust?.[name], platform) }));
  const totalWeight = weighted.reduce((sum, unit) => sum + unit.weight, 0);
  // Jobs by count (closureChunkSize) and by cargo commands (closureTargetWeight): a few dependents with many feature rows,
  // such as rightkit-agent-server, must not share one job (orthic#88: closure-1 hit the 20-minute limit on both hosts).
  const jobs = Math.min(
    settings.closureMaxJobs,
    Number.isInteger(maxJobs.closure) && maxJobs.closure >= 1 ? maxJobs.closure : Infinity,
    dependents.length,
    Math.max(Math.ceil(dependents.length / settings.closureChunkSize), Math.ceil(totalWeight / settings.closureTargetWeight)),
  );
  // #2341: four macOS agent-server checks took 989 s. Reserve a slot for them
  // while keeping the membership and cache key of the other balanced jobs.
  const server = "rightkit-agent-server";
  const isolate = host === "macos" && jobs >= 3 && dependents.includes(server);
  const buckets = balance(weighted, isolate ? jobs - 1 : jobs);
  if (isolate) {
    const group = buckets.find((b) => b.members.includes(server));
    if (group.members.length > 1) {
      group.members.splice(group.members.indexOf(server), 1);
      buckets.push({ members: [server] });
    }
  }
  buckets.forEach((bucket, index) => {
    const members = bucket.members.sort();
    const id = `closure-${index + 1}`;
    const tokens = members.map((n) => `rust-check:${n}`).join(" ");
    const inputs = members.map((name) => [name, config.rust?.[name]]);
    const key = createHash("sha256").update(JSON.stringify(inputs)).digest("hex").slice(0, 24);
    closure.push({ id, kind: "closure", tokens, units: members.length, rust: true, swift: false, cacheKey: `rk-${label}-closure-${key}` });
  });

  // npm: static groups of packages; each job builds only its packages' workspace dependency closure.
  const npmGroups = groupUnits((universe.npm ?? []).map((dir) => ({ name: dir, weight: 1 })), settings.npmTargetWeight, settings.solo);
  const npmTested = new Set(selection.npm?.test ?? []);
  for (const group of npmGroups) {
    const members = group.members.filter((dir) => npmTested.has(dir));
    if (!members.length) continue;
    const id = `npm-${idOfDir(group.anchor)}`;
    out.push({ id, kind: "npm", tokens: members.map((d) => `npm:${d}`).join(" "), units: members.length, rust: false, swift: false, cacheKey: "" });
  }

  // One named Gate build for all affected Go workspaces. The coverage check below catches any unknown owner.
  const go = [...new Set(selection.go ?? [])].sort();
  const goTokens = go.filter((id) => universe.go?.includes(id)).map((id) => `go:${id}`);
  if (goTokens.length) out.push({ id: "go", kind: "go", tokens: goTokens.join(" "), units: goTokens.length, rust: false, swift: false, cacheKey: "" });

  // Root suites, and the Swift root-manifest describe (a few seconds, macOS only).
  const rootTokens = [...(selection.root ?? []).map((id) => `root:${id}`), ...((selection.swift ?? []).includes(SWIFT_ROOT_MANIFEST) ? [`swift:${SWIFT_ROOT_MANIFEST}`] : [])];
  if (rootTokens.length) out.push({ id: "root", kind: "root", tokens: rootTokens.join(" "), units: rootTokens.length, rust: false, swift: false, cacheKey: "" });

  // Each Swift package builds and tests in its own job (macOS only; DerivedData cache).
  for (const dir of (selection.swift ?? []).filter((d) => d !== SWIFT_ROOT_MANIFEST)) {
    out.push({ id: `swift-${sanitizeId(dir.replace(/^swift\//, ""))}`, kind: "swift", tokens: `swift:${dir}`, units: 1, rust: false, swift: true, cacheKey: "" });
  }

  fitNpmJobsToWave(out, maxJobs.shards);
  fitRustJobsToWave(out, maxJobs.shards, { label, platform, config, settings });

  const byId = (a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  // Never silently drop a selected unit because its universe entry or group is missing.
  const expected = [...tested].map((name) => `rust:${name}`).concat(go.map((name) => `go:${name}`), dependents.map((name) => `rust-check:${name}`), [...npmTested].map((dir) => `npm:${dir}`), rootTokens, (selection.swift ?? []).filter((dir) => dir !== SWIFT_ROOT_MANIFEST).map((dir) => `swift:${dir}`)).sort();
  const actual = [...out, ...closure].flatMap((job) => job.tokens.split(" ")).sort();
  if (JSON.stringify(actual) !== JSON.stringify(expected)) throw new Error(`${host}: shard plan does not cover every selected unit exactly once`);
  if (new Set([...out, ...closure].map((job) => job.id)).size !== out.length + closure.length) throw new Error(`${host}: duplicate shard id`);
  if (out.length > 256 || closure.length > 256) throw new Error(`${host}: matrix exceeds 256 jobs`);
  return { shards: out.sort(byId), closure: closure.sort(byId) };
}

/** Hygiene covers tested & closure crates on every host, including their standalone consumer locks. */
export function planHygiene(selections) {
  const crates = [...new Set(selections.flatMap((s) => [...(s.rust?.test ?? []), ...(s.rust?.check ?? [])]))].sort();
  const packages = [...new Set(selections.flatMap((s) => s.npm?.test ?? []))].sort();
  return { crates, packages, tokens: crates.map((n) => `rust:${n}`).join(" ") };
}

/**
 * The changed-path base of the hygiene scans: the oldest base any runner's diff starts at (their merge base), so workflow,
 * package, scripts and docs changes of every runner are covered. Empty means "scan every tracked file": a runner with a
 * full run or no base, or a merge base that cannot be resolved. `gitRun(...args)` returns { status, stdout }.
 */
export function scanBase(selections, gitRun) {
  const isSha = (value) => /^[0-9a-f]{40}$/i.test(value ?? "");
  if (!selections.length || selections.some((s) => s.all || !isSha(s.base))) return "";
  let merged = selections[0].base;
  for (const { base } of selections.slice(1)) {
    if (base === merged) continue;
    const r = gitRun("merge-base", merged, base);
    merged = r?.status === 0 ? String(r.stdout).trim() : "";
    if (!isSha(merged)) return "";
  }
  return merged;
}

/**
 * Which units a CI run verifies (`ci-plan.mjs`). The standard is never "every unit": a run names its units, or takes them
 * from a diff. A manual dispatch must carry exactly one selector:
 *   units                 space separated gate tokens (rust:<crate> npm:<dir> ...), the `--select` grammar
 *   units_file            ci/units/<name>.json, a committed `{ "units": [ ...tokens ] }`
 *   all_units_exception   the id of an unexpired entry of ci/all-units-exceptions.json (every unit; strict exception)
 * `read(path)` returns file text, `isTracked(path)` says whether the file is committed. Throws on anything else.
 * Returns { kind: "select", tokens, source } or { kind: "all", exception }.
 *
 * A gate start (orthic#36 item 138, GC-T25) carries none of the three: the RustRight gate sends only `request_id`,
 * `expected_sha` and `expected_tree` (`gh workflow run ci.yml --ref <ref> -f ...`, rustright dispatch.go). A dispatch with
 * `expected_tree` and no selector returns { kind: "gate", tree }: its units are the commit's own diff (`selectionArgs`),
 * never every unit. With a selector the answer is the selector's, whatever `expected_tree` holds.
 */
export const UNITS_FILE_PATTERN = /^ci\/units\/[A-Za-z0-9][A-Za-z0-9._-]*\.json$/;
export const EXCEPTIONS_FILE = "ci/all-units-exceptions.json";
export function resolveDispatchRequest({ units = "", unitsFile = "", exceptionId = "", expectedTree = "", read, isTracked = () => true, now = new Date() }) {
  const given = [["units", String(units ?? "").trim()], ["units_file", String(unitsFile ?? "").trim()], ["all_units_exception", String(exceptionId ?? "").trim()]].filter(([, value]) => value);
  const tree = String(expectedTree ?? "").trim();
  if (given.length === 0 && tree) {
    if (!/^[0-9a-f]{40}$/.test(tree)) throw new Error("expected_tree must be the commit's 40 lowercase hex tree id");
    return { kind: "gate", tree };
  }
  if (given.length !== 1) {
    throw new Error(`a dispatch must set exactly one of units, units_file or all_units_exception (got ${given.length ? given.map(([name]) => name).join(" and ") : "none"}); CI never defaults to every unit`);
  }
  const [[name, value]] = given;
  if (name === "units") {
    if (/[^\w:@./ -]/.test(value)) throw new Error("units holds characters outside space separated gate tokens");
    return { kind: "select", tokens: value.split(/\s+/).join(" "), source: "units" };
  }
  if (name === "units_file") {
    if (!UNITS_FILE_PATTERN.test(value)) throw new Error(`units_file must be a ci/units/<name>.json path, got ${JSON.stringify(value)}`);
    if (!isTracked(value)) throw new Error(`units_file ${value} is not a committed file`);
    let parsed;
    try { parsed = JSON.parse(read(value)); } catch (error) { throw new Error(`units_file ${value} is unreadable JSON: ${error.message}`); }
    const list = parsed?.units;
    if (!Array.isArray(list) || !list.length || list.some((t) => typeof t !== "string" || !t || /\s/.test(t))) throw new Error(`units_file ${value} must be { "units": [ one or more gate tokens ] }`);
    return { kind: "select", tokens: list.join(" "), source: value };
  }
  let registry;
  try { registry = JSON.parse(read(EXCEPTIONS_FILE)); } catch (error) { throw new Error(`${EXCEPTIONS_FILE} is unreadable JSON: ${error.message}`); }
  const entry = (Array.isArray(registry?.exceptions) ? registry.exceptions : []).find((e) => e?.id === value);
  if (!entry) throw new Error(`all_units_exception ${JSON.stringify(value)} names no entry of ${EXCEPTIONS_FILE}; an all-units run is a strict exception`);
  if (entry.approvedBy !== "Adrian" || !String(entry.quote ?? "").trim() || !String(entry.issue ?? "").trim()) throw new Error(`exception ${value} needs approvedBy "Adrian", a quote and an issue`);
  const expires = Date.parse(entry.expires ?? "");
  if (!Number.isFinite(expires)) throw new Error(`exception ${value} has no valid expires date`);
  if (expires <= now.getTime()) throw new Error(`exception ${value} expired ${entry.expires}`);
  return { kind: "all", exception: value };
}

/**
 * Why a gate start may not go on, or null. The gate names the commit and the tree it passed; the run must be building
 * exactly those: the checkout, the commit GitHub started the run on, and the two inputs all agree.
 */
export function gateStartProblem({ head, headTree, githubSha, expectedSha, expectedTree }) {
  const hex = (value) => /^[0-9a-f]{40}$/.test(value ?? "");
  if (!hex(expectedSha) || !hex(expectedTree)) return "a gate start needs expected_sha and expected_tree, each 40 lowercase hex";
  if (!hex(head) || !hex(headTree)) return "the checkout's commit or tree cannot be read";
  if (githubSha !== expectedSha) return `the run was started on ${githubSha || "an unknown commit"}, not on expected_sha ${expectedSha}`;
  if (head !== expectedSha) return `the checkout is ${head}, not expected_sha ${expectedSha}`;
  if (headTree !== expectedTree) return `the commit's tree is ${headTree}, not expected_tree ${expectedTree}`;
  return null;
}

/**
 * Why a gate start's matrix may not go on, or null. A job's limit holds per job and G16's 60 minutes assume the matrix
 * runs in one wave, so a gate start planned with more jobs than the matrix's `max-parallel` is refused here rather than
 * run in waves of its job limit each (orthic#36 RK-06; GC-T25).
 */
export function gateStartWaveProblem({ job, planned, maxParallel }) {
  if (!Number.isInteger(maxParallel) || maxParallel < 1) return `${job} has no integer max-parallel to hold a gate start to (G16)`;
  if (planned <= maxParallel) return null;
  return `${job} is planned with ${planned} jobs but max-parallel is ${maxParallel}: its limit holds per wave, so the run would take more than one wave and pass G16's 60 minutes; narrow the gate start`;
}

/** Throws the first wave problem of a gate start's planned matrices (`plan` is planHost's { shards, closure }) for one runner key, read against ci.yml's max-parallel. */
export function assertGateStartFits({ workflow, key, plan }) {
  const limits = matrixMaxParallel(workflow, key);
  for (const [kind, planned] of [["shards", plan.shards.length], ["closure", plan.closure.length]]) {
    const problem = gateStartWaveProblem({ job: `${kind}-${key}`, planned, maxParallel: limits[kind] });
    if (problem) throw new Error(problem);
  }
}

/** The `max-parallel` of ci.yml's `shards-<key>` and `closure-<key>` matrices, as parsed from the workflow (the parser yields strings; a whole number becomes a number, anything else stays as written). */
export function matrixMaxParallel(workflow, key) {
  const read = (value) => (/^\d+$/.test(String(value)) ? Number(value) : value);
  return Object.fromEntries(["shards", "closure"].map((kind) => [kind, read(workflow?.jobs?.[`${kind}-${key}`]?.strategy?.["max-parallel"])]));
}

const GATE_START_ARM = /^\$\{\{ needs\.plan\.outputs\.gate_start == 'true' && (\d+) \|\| (\d+) \}\}$/;

/** One job's limit on a gate start, from ci.yml: a plain number, or the first arm of `gate_start == 'true' && N || M`. */
function gateStartLimit(workflow, job) {
  const value = String(workflow?.jobs?.[job]?.["timeout-minutes"]);
  if (/^\d+$/.test(value)) return Number(value);
  const arms = GATE_START_ARM.exec(value);
  if (!arms) throw new Error(`${job}: timeout-minutes ${JSON.stringify(value)} is neither a number nor the gate-start form`);
  return Number(arms[1]);
}

/** G16 along a gate start's critical path, from the limits written in ci.yml (queue time is outside every limit). */
export function gateStartEstimate(workflow) {
  const limit = (job) => gateStartLimit(workflow, job);
  const native = Math.max(...["shards-windows", "shards-macos", "closure-windows", "closure-macos"].map(limit));
  const parts = { guard: limit("private-repo-guard"), plan: limit("plan"), hygiene: limit("hygiene"), native, summary: limit("summary") };
  // After plan, hygiene then the native matrices run as one chain, beside ownership and scans; summary waits for all of them (ci.yml `needs`).
  const chains = [["hygiene + native", parts.hygiene + native], ["ownership", limit("ownership")], ["scans", limit("scans")]];
  const [longest, beside] = chains.reduce((best, chain) => (chain[1] > best[1] ? chain : best));
  const total = parts.guard + parts.plan + beside + parts.summary;
  const middle = longest === "hygiene + native" ? `hygiene ${parts.hygiene} + native ${native}` : `${longest} ${beside}`;
  return { ...parts, beside, longest, total, text: `G16 estimate (job limits; queue time not counted): guard ${parts.guard} + plan ${parts.plan} + ${middle} + summary ${parts.summary} = ${total} minutes` };
}

/** One plan over both workflows: ci.yml holds the shard matrices and ci-closure.yml alone the closure ones. */
export function planningWorkflow(ci, closure) {
  const jobs = { ...ci.jobs };
  for (const name of ["closure-windows", "closure-macos"]) {
    if (jobs[name] || !closure?.jobs?.[name]) throw new Error(`${name} belongs to ci-closure.yml alone`);
    jobs[name] = closure.jobs[name];
  }
  return { ...ci, jobs };
}

/** What a gate start diffs against: where the commit left main, so that every commit of a branch counts, or for a commit on main
 * its parent. */
export function gateStartBase({ head, parent, forked }) {
  return /^[0-9a-f]{40}$/i.test(forked ?? "") && forked !== head ? forked : parent;
}

/** A started run that selects no unit on any runner verifies nothing, and must not end green. */
export function assertSomethingSelected(selections) {
  const units = (s) => s.rust.test.length + s.rust.check.length + s.npm.test.length + s.root.length + s.swift.length + (s.go?.length ?? 0);
  if (selections.every((s) => units(s) === 0)) throw new Error("nothing selected: this start would verify no unit");
}

/**
 * The `gate.mjs --plan` arguments of one runner, and how they were chosen. Never `--all` unless the request is an all-units
 * exception. `request` is a dispatch request (above); a gate start takes the commit's own diff from `parent` (the first
 * gate start, item 138 (1); advancing the last-green marker is its own item); a push uses its last-green `base`, else its own diff from `parent`;
 * a pull request leaves the base to the gate's merge base.
 */
export function selectionArgs({ event, request = null, base = null, parent = null }) {
  if (event === "workflow_dispatch") {
    if (!request) throw new Error("a dispatch has no unit request");
    if (request.kind === "gate") {
      if (!/^[0-9a-f]{40}$/i.test(parent ?? "")) throw new Error("a gate start has no parent commit to diff against; refusing to run every unit");
      return { args: ["--base", parent], how: "gate start (diff from where the branch left main, or the parent commit)" };
    }
    return request.kind === "all" ? { args: ["--all", "--all-units-exception", request.exception], how: `all units (exception ${request.exception})` } : { args: ["--select", request.tokens], how: `units from ${request.source}` };
  }
  if (event === "pull_request") return { args: [], how: "merge base" };
  if (base) return { args: ["--base", base], how: "last-green" };
  if (/^[0-9a-f]{40}$/i.test(parent ?? "")) return { args: ["--base", parent], how: "push diff (no last-green baseline)" };
  throw new Error("no last-green baseline and no parent commit to diff the push against; refusing to run every unit");
}

/**
 * Parse the gate's `--select` list. Tokens (space separated):
 *   rust:<crate>        test, clippy and feature rows of a crate        rust-check:<crate>   compile a dependent
 *   npm:<dir>           npm package tests (dir as in packages/<name>)    root:<suite id>      root node suites
 *   swift:<package id>  Swift package, or swift/root-manifest
 * `known` holds the allowed values: { rust: Set|array, go, npm, root, swift }. Throws on an unknown token or value.
 */
export function parseSelectTokens(text, known) {
  const sets = Object.fromEntries(["rust", "go", "npm", "root", "swift"].map((k) => [k, new Set(known?.[k] ?? [])]));
  const selection = { rust: { all: false, test: [], check: [] }, npm: { all: false, test: [] }, root: [], swift: [] };
  const seen = new Set();
  for (const token of String(text ?? "").split(/\s+/).filter(Boolean)) {
    if (seen.has(token)) continue;
    seen.add(token);
    const colon = token.indexOf(":");
    const kind = colon > 0 ? token.slice(0, colon) : "";
    const value = colon > 0 ? token.slice(colon + 1) : "";
    const family = kind === "rust-check" ? "rust" : kind;
    if (!["rust", "rust-check", "go", "npm", "root", "swift"].includes(kind) || !value) throw new Error(`unknown selection token ${JSON.stringify(token)}`);
    if (!sets[family].has(value)) throw new Error(`${kind} selection names ${JSON.stringify(value)}, which is not a known ${family} unit`);
    if (kind === "rust") selection.rust.test.push(value);
    else if (kind === "rust-check") selection.rust.check.push(value);
    else if (kind === "go") (selection.go ??= []).push(value);
    else if (kind === "npm") selection.npm.test.push(value);
    else if (kind === "root") selection.root.push(value);
    else selection.swift.push(value);
  }
  const clash = selection.rust.test.filter((n) => selection.rust.check.includes(n));
  if (clash.length) throw new Error(`${clash.join(", ")} selected both as rust: and rust-check:`);
  return selection;
}

/** Parse `--steps` ("lock,fmt,test,closure,scans"); the default is lock, fmt, test and closure: `scans` runs only when named. */
export function parseSteps(text) {
  if (text === undefined || text === "") return new Set(STEPS);
  const steps = String(text).split(/[\s,]+/).filter(Boolean);
  const bad = steps.filter((s) => !KNOWN_STEPS.includes(s));
  if (bad.length || steps.length === 0) throw new Error(`unknown step(s) ${bad.map((s) => JSON.stringify(s)).join(", ") || "(none)"}; steps are ${KNOWN_STEPS.join(", ")}`);
  return new Set(steps);
}

/** Final aggregate: skips are permitted only for explicitly empty matrices. */
export function summaryVerdict(needs, { required = ["plan"], counts = {} } = {}) {
  const failures = [];
  for (const name of new Set([...required, ...Object.keys(counts), ...Object.keys(needs ?? {})])) {
    const result = needs?.[name]?.result;
    if (Object.hasOwn(counts, name)) {
      const count = counts[name];
      if (!Number.isInteger(count) || count < 0) failures.push(`${name}: invalid planned count`);
      else if (result !== (count === 0 ? "skipped" : "success")) failures.push(`${name}: ${result ?? "missing"} (planned ${count})`);
    } else if (result !== "success") failures.push(`${name}: ${result ?? "missing"}`);
  }
  return { ok: failures.length === 0, failures };
}

/** One hygiene metadata command per standalone manifest, shared by execution & publication proof. */
export function requiredConsumerLockCommands(rows = []) {
  return [...new Set(rows.map((row) => row.manifestPath))].map((manifestPath) => ({
    unit: "lock", command: `cargo metadata --manifest-path ${manifestPath} --locked --format-version 1`,
    args: ["metadata", "--manifest-path", manifestPath, "--locked", "--format-version", "1"],
  }));
}

/**
 * Freeze every gate command at planning time, including serial, feature & dependency-build rows. Every crate is its own Cargo workspace
 * (rightkit#1285): gate.mjs runs each crate's commands with cwd crates/<x>, which a command string does not carry, so the strings stay
 * `cargo <verb> -p <crate> ...` and must match the gate's run() labels exactly. Consumer rows run at the repository root.
 */
/** True when crates/<name>/Cargo.toml declares `[workspace]`: it keeps its own root and lock (crates/rightkit-mesh-ffi) and is no gate workspace. */
const declaresWorkspace = (manifest) => /^\s*\[workspace([.][^\]]*)?\]/m.test(manifest);
export const ownsWorkspace = (name, root = REPO_ROOT) => declaresWorkspace(fs.readFileSync(path.join(root, "crates", name, "Cargo.toml"), "utf8"));
/** The one command a shard runs for its root-workspace crates, in the host-independent form gate.mjs records it under. */
export const gateFetchCommand = (names) => ["gate", "fetch", ".", ...names.flatMap((name) => ["--workspace", name])].join(" ");
export const gateBuildCommand = (names) => ["gate", "build", ".", ...names.flatMap((name) => ["--workspace", name])].join(" ");

/** The argv of each `cargo check` a dependent owes: it only has to keep compiling, with its default features and with each feature set its config names.
 * One crate to a command, since a command for several would turn on a feature that one of them forgot. A full `gate build` of each (release build, lint and
 * tests) ended every closure job of #2637 at the 20-minute limit after two to five crates. */
export const dependentChecks = (name, entry = {}, platform = process.platform) => [[], ...(hostFeatureSets(entry, platform, "checkFeatureSets", name) ?? defaultCheckFeatureSets(entry, name)).filter((features) => features.length)]
  .map((features) => checkArgs(name, { features, locked: true }));
export function requiredShardCommands(tokens, { config = {}, packages = [], swiftTests = [], nativePublication, crateManifests } = {}) {
  // A caller verifying a candidate passes its manifests (Map of crates/<name> to text). This checkout's manifest still decides for
  // every crate it has, so a candidate cannot shorten its own checks; only a crate this checkout lacks is read from the candidate.
  const unknown = (name) => Boolean(crateManifests) && !fs.existsSync(path.join(REPO_ROOT, "crates", name, "Cargo.toml"));
  const owns = (name) => {
    if (crateManifests && typeof crateManifests.get(`crates/${name}`) !== "string") throw new Error(`no candidate manifest for crates/${name}`);
    return unknown(name) ? declaresWorkspace(crateManifests.get(`crates/${name}`)) : ownsWorkspace(name);
  };
  const commands = [];
  // Every crate of the root Cargo workspace is its own gate workspace: a shard proves them with one `gate build` naming each
  // (gate.mjs gateBuildPerWorkspace), whose own steps are the crate's lint, build and tests. A crate that owns its workspace
  // gets one `cargo test` from its own directory.
  const gateNames = new Set();
  const platform = nativePublication?.platform ?? process.platform;
  const add = (unit, executable, args) => {
    const effectiveArgs = executable === "cargo" && nativePublication ? oneOutput(args, nativePublication) : args;
    commands.push({ unit, command: `${executable} ${effectiveArgs.join(" ")}` });
  };
  const parts = tokens.split(/\s+/).filter(Boolean).map((token) => { const colon = token.indexOf(":"); return [token.slice(0, colon), token.slice(colon + 1)]; });
  const npm = parts.filter(([kind]) => kind === "npm").map(([, dir]) => {
    const pkg = packages.find((entry) => entry.dir === dir);
    if (!pkg) throw new Error(`no package manifest for ${dir}`);
    return pkg;
  });
  if (npm.length) add("npm:build", "pnpm", pnpmBuildClosureArgs(npm.map((pkg) => pkg.name)));
  for (const [kind, name] of parts) {
    const unit = kind === "rust-check" ? `rust:${name}` : `${kind}:${name}`;
    const entry = config.rust?.[name] ?? {};
    if (kind === "rust-check") for (const args of dependentChecks(name, entry, platform)) add(unit, "cargo", args);
    else if (kind === "go" || (kind === "rust" && !owns(name))) gateNames.add(name);
    else if (kind === "rust") {
      // The candidate alone says an unknown crate owns its workspace, so it also owes the build and lint `gate build` would have run.
      if (unknown(name)) {
        add(unit, "cargo", ["build", "--locked", "--release"]);
        add(unit, "cargo", ["clippy", "--locked", "--release", "--all-targets", "--", "-D", "warnings"]);
      }
      add(unit, "cargo", ["test", "--locked", "--release", "--no-fail-fast", "--", "--show-output"]);
    }
    else if (kind === "npm") {
      if (npm.find((pkg) => pkg.dir === name).scripts?.test) add(unit, "pnpm", ["--dir", name, "run", "test"]);
    } else if (kind === "root") {
      if (name === "scripts") add(unit, "node", ["--test", "scripts/**/*.test.mjs"]);
      else add(unit, "pnpm", ["run", name]);
    } else if (kind === "swift") {
      if (name === SWIFT_ROOT_MANIFEST) add(unit, "swift", ["package", "describe", "--type", "json"]);
      else {
        add(unit, "swift", ["build"]);
        if (swiftTests.includes(name)) add(unit, "swift", ["test"]);
        for (const { args } of swiftXcodebuilds(name).builds) add(unit, "xcodebuild", args);
      }
    } else throw new Error(`unknown shard token kind ${kind}`);
    // Both tested crates & closure-only dependents must compile every standalone consumer row.
    // gate.mjs validates rows before exposing a plan; freeze precisely the same locked invocation.
    if (kind === "rust" || kind === "rust-check") {
      for (const row of entry.consumerRows ?? []) {
        for (const target of row.targets?.length ? row.targets : [null]) add(unit, "cargo", [row.kind ?? "check", "--manifest-path", row.manifestPath, "--locked", ...(target ? ["--target", target] : []), ...(row.args ?? [])]);
      }
    }
  }
  const go = parts.filter(([kind]) => kind === "go").map(([, name]) => name).sort();
  if (go.length) commands.push({ unit: "gate:go-fetch", command: gateFetchCommand(go) });
  if (gateNames.size) commands.push({ unit: "gate:root", command: gateBuildCommand([...gateNames].sort()) });
  if (!commands.length) throw new Error("nonempty shard has no required commands");
  return commands;
}

/** Reports must prove exactly every frozen command, plus internally consistent aggregate rows. */
export function evidenceVerdict(expected, reports, sha) {
  const failures = [];
  if (!Array.isArray(expected)) return { ok: false, failures: ["missing evidence plan"] };
  const artifacts = new Set();
  const count = (value) => Number.isSafeInteger(value) && value >= 0;
  for (const job of expected) {
    if (!job?.artifact || artifacts.has(job.artifact)) { failures.push("duplicate or invalid evidence job"); continue; }
    artifacts.add(job.artifact);
    const fail = (reason) => failures.push(`${job.artifact}: ${reason}`);
    const report = reports[job.artifact];
    if (!report) { fail("missing shard report"); continue; }
    if (report.sha !== sha || report.host !== job.host || report.selection !== job.tokens || report.steps !== job.steps) fail("report does not match planned commit, host, selection & steps");
    if (!Array.isArray(job.commands) || !job.commands.length || job.commands.some((command) => typeof command?.unit !== "string" || !command.unit || typeof command?.command !== "string" || !command.command) || !Array.isArray(report.results) || !report.results.length || !Array.isArray(report.rows) || !report.rows.length) { fail("empty or incomplete command proof"); continue; }
    const signature = (row) => JSON.stringify([row?.unit, row?.command]);
    const required = job.commands.map(signature).sort();
    if (JSON.stringify(required) !== JSON.stringify(report.results.map(signature).sort())) fail("command coverage differs from plan");
    for (const result of report.results) {
      if (!result || result.ok !== true || result.code !== 0 || result.timedOut !== false || !count(result.seconds) || result.isTest !== TEST_COMMAND.test(result.command ?? "") || ["executed", "failed", "ignored", "skipped", "binaries"].some((key) => !count(result[key])) || result.failed !== 0) fail(`failed or incomplete command ${result?.command ?? "missing"}`);
    }
    const units = new Set(job.commands.map((command) => command.unit));
    const seen = new Set();
    for (const row of report.rows) {
      if (!row || seen.has(row.id) || !units.has(row.id)) { fail("unexpected or duplicate unit row"); continue; }
      seen.add(row.id);
      const results = report.results.filter((result) => result?.unit === row.id);
      if (row.ok !== true || typeof row.known !== "boolean" || !Array.isArray(row.failed) || row.failed.length || !count(row.seconds) || !count(row.skipped) || row.seconds !== results.reduce((sum, result) => sum + result.seconds, 0) || row.skipped !== results.reduce((sum, result) => sum + result.skipped, 0)) fail(`failed or inconsistent unit row ${row.id}`);
    }
    if (seen.size !== units.size) fail("missing unit row");
  }
  return { ok: failures.length === 0, failures };
}

// Pure selection logic for the RightKit CI gate: which crates, packages and Swift packages a set
// of changed paths touches. No process, no filesystem: everything arrives as arguments, so the
// same functions back the gate, its `--plan` mode and the unit test.

// CI planning code needs real test and dependent reports on each runner.
// It changes the plan, not the compiler inputs of every unit. Keep the usual
// closures and all product selections when a commit also changes source.
const PLANNER_INPUTS = new Set([
  "scripts/ci/ci-plan.mjs", "scripts/ci/select.mjs", "scripts/ci/gate-evidence.mjs",
  "scripts/ci/ci-plan-command-coverage.test.mjs", "scripts/ci/ci-plan-selection.test.mjs",
]);
const changesPlanner = (paths) => paths.some((p) => PLANNER_INPUTS.has(p));

// Only the reviewed installer upgrade and its planner wiring (#2336). Check the old
// and new committed blobs together. Any other change still needs its own review.
const SCAN_UPGRADE = new Map([
  [".github/workflows/ci.yml", ["fef06e48bf7f89ab9e2a8bb339706718db307bf6", "fda8520c8664de055902c095b85478be7758ba23"]],
  ["scripts/ci/gate.mjs", ["87529667a21d986af774f56e17d32e477362380a", "891e489583141ac92ca84fa9ae1b746d2466f086"]],
]);
// gate.mjs already supplies both Git blobs to this hook. Keep the closure
// planner review distinct from scanner approval, even on a mixed diff.
const SHARDS = "scripts/ci/shards.mjs";
const NATIVE_BUDGET = Symbol("shared native budget and Windows Vulkan provisioning #2337 #2371");
const MAC_SERVER = Symbol("dedicated macOS agent-server checks #2341");
const RUST_BATCH = Symbol("reviewed Rust job grouping #2337");
const CLOSURE_SPLIT = Symbol("reviewed closure split #2350");
const SPLIT_WITH_BUDGET = Symbol("reviewed closure split with native cleanup budget");
const workflow = ".github/workflows/ci.yml";
const reviewedBudget = ([before, after]) =>
  before === "c4cad4990991a115b0c4fd3d31bfbf2946abee13" && after === "648d7c27708ea2f53d5d3c8146138d550920523d";

export function reviewedScanUpgrade(paths, blobs) {
  if (paths.includes(SHARDS) && paths.includes(workflow) && paths.includes("scripts/ci/gate.mjs")) {
    const [oldPlan, newPlan] = blobs(SHARDS);
    const [oldCI, newCI] = blobs(workflow);
    const [oldGate, newGate] = blobs("scripts/ci/gate.mjs");
    if (oldGate === "891e489583141ac92ca84fa9ae1b746d2466f086" && newGate === "742488884e8828e6449b3fe5992a01682137765a" &&
        oldPlan === "52e61c0738cf3bc83150e67a3ba045a77e008e75" && newPlan === "d0b43261f68ecd757b12d808a5e1c911344bf3d8" &&
        oldCI === "855332c93b8d9ebf10944a3a458b802b5feadc2c" && newCI === "8c8bbd52e2f34f0bbe5e0e3bcc56be588d17c813") return NATIVE_BUDGET;
  }
  if (paths.includes(SHARDS)) {
    const [before, after] = blobs(SHARDS);
    if (before === "8fc00cdec42e26193244658b59c580ddc1f998f4" && after === "52e61c0738cf3bc83150e67a3ba045a77e008e75" && paths.includes(workflow)) {
      const [oldCI, newCI] = blobs(workflow);
      return oldCI === "648d7c27708ea2f53d5d3c8146138d550920523d" && newCI === "855332c93b8d9ebf10944a3a458b802b5feadc2c" ? MAC_SERVER : false;
    }
    if (before === "284285cef181cd8bbfa626f23ba3abb394662ab6" && after === "8fc00cdec42e26193244658b59c580ddc1f998f4") {
      return paths.includes(workflow) ? false : RUST_BATCH;
    }
    if (before !== "7b153186dcdbbedee5bf1929383283193b1b00ce" || after !== "284285cef181cd8bbfa626f23ba3abb394662ab6") return false;
    if (!paths.includes(workflow)) return CLOSURE_SPLIT;
    return reviewedBudget(blobs(workflow)) ? SPLIT_WITH_BUDGET : false;
  }
  // #2340 added a second install and an unzip shim after #2336 had fixed both.
  // Restore exactly the workflow already qualified with this planner. A changed
  // gate.mjs must still go through the paired review below.
  if (paths.includes(workflow) && !paths.includes("scripts/ci/gate.mjs")) {
    const [before, after] = blobs(workflow);
    const reviewed = SCAN_UPGRADE.get(workflow)[1];
    // #2351 removes push admission and its baseline lookup. Keep native
    // scanner, release and dependent coverage for this exact transition.
    return (before === "59e0a5de4b05937b96d9903db30d2aafdd5cbc97" && after === reviewed) ||
      (before === reviewed && after === "c4cad4990991a115b0c4fd3d31bfbf2946abee13") ||
      // #2366 reallocates six minutes to native setup and cleanup inside the same G16 budget.
      reviewedBudget([before, after]);
  }
  for (const [file, [before, after]] of SCAN_UPGRADE) {
    if (!paths.includes(file)) return false;
    const [base, head] = blobs(file);
    if (base !== before || head !== after) return false;
  }
  return true;
}

/**
 * Paths that change what every Rust unit means. There is no root Cargo.toml or Cargo.lock: every crates/<x> is its own Cargo
 * workspace with its own lock (rightkit#1285), so a manifest or lock change is a change under that crate's directory.
 */
export const RUST_GLOBAL = [
  /^rust-toolchain(\.toml)?$/, /^\.cargo\//, /^\.rightgit\.json$/,
  /^\.github\/workflows\/ci\.yml$/, /^\.github\/actions\/rk-setup\//, /^scripts\/gate\.sh$/, /^scripts\/ci\/(gate|ci-summary|shards|secret-scan|test-results|provision-chrome|provision-ort)\.mjs$/, /^ci\/(shards\.json|chrome-for-testing\.json)$/, /^crates\/rightkit-ffmpeg\/catalog\/native-libraries\.json$/,
];
/**
 * Inputs outside crates/<x>/ that one crate (and so its dependents) compiles. Everything else a crate reads is under its own directory
 * or a `paths` entry of its ci/gate.config.json row. Listed explicitly: a shared input is never inferred.
 */
export const RUST_SHARED_INPUTS = [
  { re: /^vendor\/citationberg\//, crates: ["rightkit-typeset"] }, // [patch.crates-io] citationberg path = "../../vendor/citationberg"
];
/** Paths that change what every npm unit means. */
export const NPM_GLOBAL = [
  /^package\.json$/, /^pnpm-lock\.yaml$/, /^pnpm-workspace\.yaml$/, /^\.rightgit\.json$/,
  /^\.github\/workflows\/ci\.yml$/, /^\.github\/actions\/rk-setup\//, /^scripts\/gate\.sh$/, /^scripts\/ci\/(gate|ci-summary|shards|secret-scan|test-results|provision-chrome|provision-ort)\.mjs$/, /^ci\/(shards\.json|chrome-for-testing\.json)$/, /^crates\/rightkit-ffmpeg\/catalog\/native-libraries\.json$/,
];
/** Files inside a unit that cannot change its behaviour. */
const INERT = [/(^|\/)CHANGELOG\.md$/, /(^|\/)runtime-budget\.evidence\//];

const inert = (p) => INERT.some((re) => re.test(p));
const under = (p, dir) => p === dir || p.startsWith(`${dir}/`);

// A global input invalidates every unit, but is never authority to schedule every unit.
// Named selection bypasses diff selection; only the gate's validated all-units route passes all=true.
function refuseGlobalExpansion(changedPaths, patterns, registry, scanUpgrade) {
  const reviewed = (p) => {
    if (scanUpgrade === NATIVE_BUDGET) return p === SHARDS || p === workflow || p === "scripts/ci/gate.mjs";
    if (scanUpgrade === SPLIT_WITH_BUDGET || scanUpgrade === MAC_SERVER) return p === SHARDS || p === workflow;
    if (scanUpgrade === CLOSURE_SPLIT || scanUpgrade === RUST_BATCH) return p === SHARDS;
    return scanUpgrade === true && SCAN_UPGRADE.has(p);
  };
  const global = changedPaths.filter((p) => !reviewed(p) && patterns.some((re) => re.test(p)));
  if (global.length) throw new Error(`${registry} global input(s) changed: ${global.join(", ")}; define reviewed coverage for the shared input before dispatch. CI cannot expand a diff to every unit`);
}

/**
 * Parse Cargo.lock into name -> { signatures: string[], deps: Set<name> }.
 * A package's signature covers version, source, checksum and its dependency list, so any change
 * to what gets compiled changes it. Dependency edges are by name: over-approximate, never under.
 */
export function parseLock(text) {
  const packages = new Map();
  for (const block of String(text ?? "").split(/^\[\[package\]\]\s*$/m).slice(1)) {
    const name = /^name = "([^"]+)"/m.exec(block)?.[1];
    if (!name) continue;
    const field = (key) => new RegExp(`^${key} = "([^"]*)"`, "m").exec(block)?.[1] ?? "";
    const depsRaw = /^dependencies = \[([^\]]*)\]/m.exec(block)?.[1] ?? "";
    const deps = [...depsRaw.matchAll(/"([^"\s]+)[^"]*"/g)].map((m) => m[1]);
    const entry = packages.get(name) ?? { signatures: [], deps: new Set() };
    entry.signatures.push([field("version"), field("source"), field("checksum"), deps.join(",")].join("|"));
    for (const dep of deps) entry.deps.add(dep);
    packages.set(name, entry);
  }
  for (const entry of packages.values()) entry.signatures.sort();
  return packages;
}

/** Names whose lock entry is new or different in `next`. */
export function changedLockNames(previous, next) {
  const changed = new Set();
  for (const [name, entry] of next) {
    const before = previous.get(name);
    if (!before || before.signatures.join("\n") !== entry.signatures.join("\n")) changed.add(name);
  }
  return changed;
}

/** Every package name reachable from `name` through the lock graph, `name` excluded. */
export function reach(lock, name, memo = new Map()) {
  if (memo.has(name)) return memo.get(name);
  const seen = new Set();
  const stack = [...(lock.get(name)?.deps ?? [])];
  while (stack.length) {
    const next = stack.pop();
    if (seen.has(next)) continue;
    seen.add(next);
    for (const dep of lock.get(next)?.deps ?? []) stack.push(dep);
  }
  seen.delete(name);
  memo.set(name, seen);
  return seen;
}

/**
 * members: [{ name, dir, extraPaths?: string[] }]. Returns { all, test: name[], check: name[] }.
 * Every crate is its own Cargo workspace with its own Cargo.lock, so the lock, the manifest and the third-party packages a crate
 * compiles all live under its directory: a change there is a change to that crate.
 * `test`: a file under the crate's directory (or one of its `paths`, or a listed shared input) changed, or its gate config changed.
 * `check`: `dependents(test)` names it: it path-depends on a `test` crate, transitively, and must still compile. `dependents` comes from
 * packages/release/crate-workspaces.mjs reverseDependents over the manifests' path dependencies (injected: this file reads nothing).
 */
export function selectRust({ changedPaths, scanUpgrade = false, members, dependents = () => new Set(), configChanged = new Set(), all = false }) {
  const names = members.map((m) => m.name).sort();
  if (all) {
    return { all: true, test: names, check: [] };
  }
  refuseGlobalExpansion(changedPaths, RUST_GLOBAL, "Rust", scanUpgrade);
  const memberNames = new Set(names);
  const test = new Set();
  if (scanUpgrade === NATIVE_BUDGET) {
    for (const name of ["rightkit-agent-server", "rightkit-agent-coding-tools", "rightkit-agent-engine-mobile-runtime", "rightkit-agent-engine-core"]) {
      if (!memberNames.has(name)) throw new Error("CI planner coverage requires " + name);
      test.add(name);
    }
  } else if (scanUpgrade === MAC_SERVER) {
    for (const name of ["rightkit-context-protocol", "rightkit-memory-core"]) {
      if (!memberNames.has(name)) throw new Error("CI planner coverage requires " + name);
      test.add(name);
    }
  } else if (scanUpgrade === RUST_BATCH) {
    // Six independent groups force actual consolidation on the five-slot Mac runner.
    for (const unit of ["adapt-taste", "content-proof", "contrast", "decimal", "feed", "i18n"]) {
      const name = "rightkit-" + unit;
      if (!memberNames.has(name)) throw new Error("CI planner coverage requires " + name);
      test.add(name);
    }
  } else if (scanUpgrade || changesPlanner(changedPaths)) {
    // The three actual dependents of engine-core reproduce #2337's eight checks.
    const fixture = scanUpgrade === CLOSURE_SPLIT || scanUpgrade === SPLIT_WITH_BUDGET ? "rightkit-agent-engine-core" : "rightkit-chat-bridge";
    if (!memberNames.has(fixture)) throw new Error(`CI planner coverage requires ${fixture}`);
    test.add(fixture);
  }
  for (const member of members) {
    const dirs = [member.dir, ...(member.extraPaths ?? []).map((p) => p.replace(/\/$/, ""))];
    const touched = changedPaths.some((p) => !inert(p) && dirs.some((dir) => under(p, dir)));
    if (touched || configChanged.has(member.name)) test.add(member.name);
  }
  for (const { re, crates } of RUST_SHARED_INPUTS) {
    if (changedPaths.some((p) => re.test(p))) for (const name of crates) if (memberNames.has(name)) test.add(name);
  }
  const check = [...dependents([...test])].filter((name) => memberNames.has(name) && !test.has(name)).sort();
  return { all: false, test: [...test].sort(), check };
}

/**
 * packages: [{ name, dir, deps: string[] }] (deps: workspace package names of any kind).
 * A changed package selects itself and everything that depends on it, transitively.
 */
export function selectNpm({ changedPaths, scanUpgrade = false, packages, all = false }) {
  const dirs = packages.map((p) => p.dir).sort();
  if (all) return { all: true, test: dirs };
  refuseGlobalExpansion(changedPaths, NPM_GLOBAL, "npm", scanUpgrade);
  const selected = new Set(packages.filter((pkg) => changedPaths.some((p) => !inert(p) && under(p, pkg.dir))).map((p) => p.name));
  // The Windows installer runs only in the release package shard.
  if (scanUpgrade === true || scanUpgrade === SPLIT_WITH_BUDGET) {
    if (!packages.some((p) => p.name === "@rightkit/release")) throw new Error("scan tool upgrade requires @rightkit/release");
    selected.add("@rightkit/release");
    selected.add("@rightkit/ci"); // Exercise both tool packages and their consumers for the installer upgrade.
  }
  for (let grew = true; grew;) {
    grew = false;
    for (const pkg of packages) {
      if (!selected.has(pkg.name) && pkg.deps.some((dep) => selected.has(dep))) { selected.add(pkg.name); grew = true; }
    }
  }
  // For planner changes alone, use a smoke test without selecting the whole consumer graph.
  if (scanUpgrade || changesPlanner(changedPaths)) {
    const fixture = "@rightkit/ci";
    if (!packages.some((p) => p.name === fixture)) throw new Error(`CI planner coverage requires ${fixture}`);
    selected.add(fixture);
  }
  return { all: false, test: packages.filter((p) => selected.has(p.name)).map((p) => p.dir).sort() };
}

/** suites: [{ id, paths: string[] }]. Selected when any of its paths changed, or on a full run. */
export function selectByPaths({ changedPaths, suites, all = false }) {
  return suites.filter((s) => all || changedPaths.some((p) => !inert(p) && s.paths.some((dir) => under(p, dir.replace(/\/$/, ""))))).map((s) => s.id);
}

/** Crate names whose entry differs between two gate configs. */
export function changedConfigCrates(previous, next) {
  const a = previous?.rust ?? {}; const b = next?.rust ?? {};
  return new Set([...new Set([...Object.keys(a), ...Object.keys(b)])].filter((k) => JSON.stringify(a[k]) !== JSON.stringify(b[k])));
}

/**
 * Explicit unit selection for a publish verification run: named units are tested in the order
 * given; `lock` (name -> entry, built from the Cargo.lock that governs each crate: the root lock, or a crate's own) must contain each requested crate. Reverse workspace dependents
 * belong to ordinary CI selection, never this publication request. `registry` is "crates" (units are crate names, `members` as for selectRust) or "npm" (units are package names, `packages` as
 * for selectNpm, each with `scripts`). Returns the shapes selectRust and selectNpm return, so the
 * gate runs them unchanged, plus `excluded` and `noTest`: the units the gate will NOT run on `host`
 * and has been explicitly allowed not to.
 *
 * Nothing is skipped silently. A crate whose `config.rust[name].os` omits `host` throws unless
 * `allowHostExclusion` names it; an npm package without a `test` script qualifies without being named in
 * `allowNoTest` (end-to-end tests only), and a name given there must lack a `test` script; an allow entry naming a unit that is not in `units` throws.
 */
export function selectUnits({ registry, units, members = [], packages = [], lock = null, host = null, config = {}, allowHostExclusion = [], allowNoTest = [], allowIgnored = [], allowMissingAssets = [], assetGated = {} }) {
  if (!Array.isArray(units) || units.length === 0) throw new Error("no units named");
  const unique = [...new Set(units)];
  for (const [label, list] of [["allow_host_exclusion", allowHostExclusion], ["allow_no_test", allowNoTest], ["allow_ignored", allowIgnored], ["allow_missing_assets", allowMissingAssets]]) {
    const stray = list.filter((name) => !unique.includes(name));
    if (stray.length) throw new Error(`${label} names ${stray.join(", ")}, which are not units of this request`);
  }
  // A unit whose tests need assets this workflow does not provision (ci/asset-gated.json) runs only when
  // the request names it in allow_missing_assets; naming any other unit there is an error.
  const gated = assetGated?.[registry] ?? {};
  const unnamed = unique.filter((name) => Object.hasOwn(gated, name) && !allowMissingAssets.includes(name));
  if (unnamed.length) throw new Error(`${unnamed.join(", ")} need assets the publish workflow does not provision (ci/asset-gated.json); name each in allow_missing_assets`);
  const notGated = allowMissingAssets.filter((name) => !Object.hasOwn(gated, name));
  if (notGated.length) throw new Error(`allow_missing_assets names ${notGated.join(", ")}, which ci/asset-gated.json does not list for ${registry}`);
  if (registry === "crates") {
    if (!(lock instanceof Map)) throw new Error("crates selection requires the per-crate lock graph to validate requested crates");
    const known = new Set(members.map((m) => m.name));
    const unknown = unique.filter((name) => !known.has(name));
    if (unknown.length) throw new Error(`unknown crate(s): ${unknown.join(", ")}`);
    const incomplete = unique.filter((name) => !lock.has(name));
    if (incomplete.length) throw new Error(`crate lock graph is incomplete; the Cargo.lock that governs each crate does not list member(s): ${incomplete.join(", ")}`);
    if (allowNoTest.length) throw new Error("allow_no_test applies to npm packages only");
    const excluded = []; const refused = [];
    for (const name of unique) {
      const os = config.rust?.[name]?.os;
      if (!host || !os || os.includes(host)) continue;
      if (allowHostExclusion.includes(name)) excluded.push(name); else refused.push(`${name} (restricted to ${os.join(", ")})`);
    }
    if (refused.length) throw new Error(`${refused.join(", ")} would be skipped on ${host}; name each in allow_host_exclusion or lift the restriction`);
    const test = unique.filter((n) => !excluded.includes(n));
    return { rust: { all: false, test, check: [] }, npm: { all: false, test: [] }, excluded, noTest: [] };
  }
  if (registry === "npm") {
    const byName = new Map(packages.map((p) => [p.name, p]));
    const unknown = unique.filter((name) => !byName.has(name));
    if (unknown.length) throw new Error(`unknown npm package(s): ${unknown.join(", ")}`);
    if (allowHostExclusion.length) throw new Error("allow_host_exclusion applies to crates only");
    const noTest = unique.filter((name) => !byName.get(name).scripts?.test);
    // End-to-end tests only (Adrian, 2026-11-03): a package with no test script qualifies without being named in allow_no_test.
    const unused = allowNoTest.filter((name) => !noTest.includes(name));
    if (unused.length) throw new Error(`allow_no_test names ${unused.join(", ")}, which has a test script`);
    return { rust: { all: false, test: [], check: [] }, npm: { all: false, test: unique.filter((n) => !noTest.includes(n)).map((name) => byName.get(name).dir) }, excluded: [], noTest };
  }
  throw new Error(`registry must be npm or crates, got ${JSON.stringify(registry)}`);
}

const BUILD_NAME = /^(?:@[a-z0-9][a-z0-9._-]{0,63}\/)?[a-z0-9][a-z0-9._-]{0,63}$/;

/**
 * pnpm arguments that build exactly the named workspace packages plus everything they depend on (`name...`
 * selects the package and its workspace dependency closure), in dependency order, one at a time. Nothing
 * outside that closure is built, so an unrelated package that does not build cannot block a publish.
 *
 * `--if-present` lets a selected package without a `build` script pass (a plain-JS unit such as @rightkit/release,
 * whose closure may hold no `build` script at all, otherwise fails with ERR_PNPM_RECURSIVE_RUN_NO_SCRIPT and
 * nothing can be packed); a `build` script that exists and fails still fails the run. It goes before `run`:
 * pnpm forwards options placed after the script name to the script itself.
 */
export function pnpmBuildClosureArgs(names) {
  const unique = [...new Set(names ?? [])];
  if (unique.length === 0) throw new Error("no packages to build");
  // ".." is refused as well: pnpm reads a trailing or leading "..." as a dependency/dependent selector.
  const bad = unique.filter((name) => typeof name !== "string" || !BUILD_NAME.test(name) || name.includes(".."));
  if (bad.length) throw new Error(`refusing to build unsafe package name(s): ${bad.map(String).join(", ")}`);
  return ["--workspace-concurrency=1", "--if-present", ...unique.flatMap((name) => ["--filter", `${name}...`]), "run", "build"];
}

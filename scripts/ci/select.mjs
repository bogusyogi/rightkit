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
const CI_HARNESS_PATTERNS = [
  /^\.github\/workflows\/(crate-loop|lost-runner)\.yml$/, /^\.github\/scripts\/install-gate-release\.sh$/, /^scripts\/ci\/crate-loop\.mjs$/,
  /^\.github\/workflows\/ci(-closure)?\.yml$/, /^\.github\/actions\/rk-setup\//, /^scripts\/gate\.sh$/,
  /^scripts\/ci\/(gate|gate-preflight|ci-summary|shards|secret-scan|test-results|provision-chrome|provision-ort|provision-zig)\.mjs$/,
  /^ci\/shards\.json$/,
];
const changesPlanner = (paths) => paths.some((p) => PLANNER_INPUTS.has(p));
const changesCiHarness = (paths) => paths.some((p) => CI_HARNESS_PATTERNS.some((re) => re.test(p)));

/**
 * Paths that change what every Rust unit means. A change of the root Cargo.toml selects the crates that inherit what changed in it
 * (sharedManifestChange).
 */
export const RUST_GLOBAL = [
  /^rust-toolchain(\.toml)?$/, /^\.cargo\//, /^\.rightgit\.json$/,
  /^ci\/chrome-for-testing\.json$/, /^crates\/rightkit-ffmpeg\/catalog\/native-libraries\.json$/,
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
  /^ci\/chrome-for-testing\.json$/, /^crates\/rightkit-ffmpeg\/catalog\/native-libraries\.json$/,
];
/** Files inside a unit that cannot change its behaviour. */
const INERT = [/(^|\/)CHANGELOG\.md$/, /(^|\/)runtime-budget\.evidence\//];

const inert = (p) => INERT.some((re) => re.test(p));
const under = (p, dir) => p === dir || p.startsWith(`${dir}/`);

// A global input invalidates every unit, but is never authority to schedule every unit.
// Named selection bypasses diff selection; only the gate's validated all-units route passes all=true.
function refuseGlobalExpansion(changedPaths, patterns, registry) {
  const global = changedPaths.filter((p) => patterns.some((re) => re.test(p)));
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
    if (!name) throw new Error("Cargo.lock package record has no name");
    const field = (key) => new RegExp(`^${key} = "([^"]*)"`, "m").exec(block)?.[1] ?? "";
    const depsRaw = /^dependencies = \[([^\]]*)\]/m.exec(block)?.[1] ?? "";
    const refs = [...depsRaw.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    const deps = refs.map((ref) => ref.split(" ")[0]);
    const unit = { name, version: field("version"), source: field("source"), checksum: field("checksum"), refs };
    if (!unit.version) throw new Error(`Cargo.lock package ${name} has no version`);
    const entry = packages.get(name) ?? { signatures: [], deps: new Set(), units: [] };
    entry.signatures.push([unit.version, unit.source, unit.checksum, deps.join(",")].join("|"));
    entry.units.push(unit);
    for (const dep of deps) entry.deps.add(dep);
    packages.set(name, entry);
  }
  for (const entry of packages.values()) entry.signatures.sort();
  return packages;
}

/**
 * Parse a pnpm v9 lockfile (its last YAML document) by its fixed two-space layout, the way parseLock reads Cargo.lock:
 * importers: dir -> { text, refs }, entries: key -> { text, refs }. An entry's text is its `snapshots:` block plus the
 * `packages:` block of the same name without peers (resolution and integrity); refs are the `name@version` keys its
 * dependency lines name. Over-approximate, never under. `config` is every earlier document (configDependencies).
 */
export function parsePnpmLock(text) {
  const docs = String(text ?? "").split(/^---$/m);
  const body = docs.pop();
  const sections = new Map();
  let section = null;
  let key = null;
  for (const line of body.split("\n")) {
    if (/^\S/.test(line)) { section = /^([a-zA-Z]+):/.exec(line)?.[1] ?? null; key = null; if (section) sections.set(section, new Map()); continue; }
    if (!section || !line.trim()) continue;
    const top = /^  (\S.*):\s*(\{\})?$/.exec(line);
    if (top && !line.startsWith("   ")) { key = top[1].replace(/^'(.*)'$/, "$1"); sections.get(section).set(key, []); if (top[2]) sections.get(section).get(key).push(top[2]); continue; }
    if (key) sections.get(section).get(key).push(line);
  }
  // `link:` is a workspace package (its own importer); an npm alias's version is the aliased `name@version` key itself.
  const ref = (name, version) => (version.startsWith("link:") ? null : /^@?[^@(]+@/.test(version) ? version : `${name.replace(/^'(.*)'$/, "$1")}@${version}`);
  const importerRefs = (lines) => {
    const refs = new Set();
    let name = null;
    for (const line of lines) {
      const dep = /^      (\S+):$/.exec(line);
      if (dep) { name = dep[1]; continue; }
      const version = /^        version: (\S+)$/.exec(line)?.[1];
      const r = name && version ? ref(name, version.replace(/^'(.*)'$/, "$1")) : null;
      if (r) refs.add(r);
    }
    return refs;
  };
  const entryRefs = (lines) => new Set(lines.map((l) => /^      (\S+): (\S+)$/.exec(l)).filter(Boolean).map((m) => ref(m[1], m[2].replace(/^'(.*)'$/, "$1"))).filter(Boolean));
  const packages = sections.get("packages") ?? new Map();
  const importers = new Map([...(sections.get("importers") ?? new Map())].map(([dir, lines]) => [dir, { text: lines.join("\n"), refs: importerRefs(lines) }]));
  const entries = new Map();
  for (const [k, lines] of sections.get("snapshots") ?? new Map()) {
    const bare = k.replace(/\(.*$/, "");
    entries.set(k, { text: `${lines.join("\n")}\n--\n${(packages.get(bare) ?? []).join("\n")}`, refs: entryRefs(lines) });
  }
  return { config: docs.join("---"), importers, entries };
}

/**
 * Importer directories whose locked dependency closure differs between two pnpm lockfiles: the importer's own block
 * changed, or an entry it reaches changed. `config` is true when the configDependencies document changed: that is still a
 * global input and selects nothing here.
 */
export function changedPnpmImporters(previousText, nextText) {
  const before = parsePnpmLock(previousText);
  const after = parsePnpmLock(nextText);
  const changedEntries = new Set([...after.entries].filter(([k, e]) => before.entries.get(k)?.text !== e.text).map(([k]) => k));
  const reaches = (refs) => {
    const seen = new Set();
    const stack = [...refs];
    while (stack.length) {
      const k = stack.pop();
      if (seen.has(k)) continue;
      seen.add(k);
      if (changedEntries.has(k)) return true;
      for (const r of after.entries.get(k)?.refs ?? []) stack.push(r);
    }
    return false;
  };
  const dirs = new Set();
  for (const [dir, imp] of after.importers) if (before.importers.get(dir)?.text !== imp.text || reaches(imp.refs)) dirs.add(dir);
  for (const dir of before.importers.keys()) if (!after.importers.has(dir)) dirs.add(dir);
  return { config: before.config !== after.config, dirs };
}

/**
 * True when the only change to pnpm-workspace.yaml is `- '!packages/<name>'` lines for folders that `isNew` says the
 * base did not have. Such a folder was never in the workspace, so no other package's meaning changes.
 */
export function onlyNewFoldersExcluded(previousText, nextText, isNew) {
  const split = (text) => {
    const excluded = new Set();
    const rest = text.split(/\r?\n/).filter((line) => {
      if (/^\s*(#.*)?$/.test(line)) return false;
      const dir = /^  - '!(packages\/[a-z0-9-]+)'$/.exec(line)?.[1];
      if (dir) excluded.add(dir);
      return !dir;
    });
    return { excluded, rest: rest.join("\n") };
  };
  const before = split(previousText);
  const after = split(nextText);
  return before.rest === after.rest
    && [...before.excluded].every((dir) => after.excluded.has(dir))
    && [...after.excluded].every((dir) => before.excluded.has(dir) || isNew(dir));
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

// Cargo.lock disambiguates a dependency name with its version and source when needed.
// Keep exact package IDs here; the older name graph remains available to its other callers.
function lockIdentityGraph(lock) {
  const units = new Map();
  const byName = new Map();
  if (!lock.size) throw new Error("Cargo.lock contains no package identities");
  for (const entry of lock.values()) {
    if (!entry.units?.length) throw new Error("Cargo.lock has incomplete package identities");
    for (const unit of entry.units ?? []) {
      const id = JSON.stringify([unit.name, unit.version, unit.source]);
      if (!unit.version || units.has(id)) throw new Error(`Cargo.lock ambiguous or incomplete package identity: ${id}`);
      units.set(id, unit);
      const names = byName.get(unit.name) ?? [];
      names.push(id);
      byName.set(unit.name, names);
    }
  }
  const edges = new Map();
  for (const [id, unit] of units) {
    const refs = unit.refs.map((ref) => {
      const fields = /^(\S+)(?: (\S+)(?: \((.+)\))?)?$/.exec(ref);
      const candidates = fields ? (byName.get(fields[1]) ?? []).filter((key) => {
        const dep = units.get(key);
        return (!fields[2] || fields[2] === dep.version) && (!fields[3] || fields[3] === dep.source);
      }) : [];
      if (candidates.length !== 1) throw new Error(`Cargo.lock ambiguous or unresolved dependency ${JSON.stringify(ref)} of ${id}`);
      return candidates[0];
    });
    edges.set(id, new Set(refs));
  }
  return { units, byName, edges };
}

/**
 * Tests direct users of changed external package identities, and checks all other members reaching them.
 * Compare both locks to catch removals as well as additions. A dependency spelled with a version or source
 * rather than a bare name does not change its resolved identity. Never narrow an ambiguous or missing edge.
 */
export function lockChange(previous, next, members) {
  const before = lockIdentityGraph(previous), after = lockIdentityGraph(next);
  const edgeKeys = (graph, id) => [...(graph.edges.get(id) ?? [])].sort();
  const signature = (graph, id) => JSON.stringify([graph.units.get(id)?.checksum, edgeKeys(graph, id).map((key) => graph.units.get(key).name).sort()]);
  const changed = new Map(), rewired = new Set();
  for (const [id, unit] of [...before.units, ...after.units]) {
    if (unit.source && (!before.units.has(id) || !after.units.has(id) || signature(before, id) !== signature(after, id))) changed.set(id, unit.name);
    else if (unit.source && JSON.stringify(edgeKeys(before, id)) !== JSON.stringify(edgeKeys(after, id))) rewired.add(id);
  }
  const test = new Set(), check = new Set(), reached = new Set();
  for (const graph of [before, after]) {
    const memo = new Map();
    const dependencyGraph = new Map([...graph.edges].map(([id, deps]) => [id, { deps }]));
    for (const name of members) {
      for (const id of (graph.byName.get(name) ?? []).filter((key) => !graph.units.get(key).source)) {
        const direct = graph.edges.get(id), all = reach(dependencyGraph, id, memo);
        if (before.units.has(id) && after.units.has(id)) {
          const external = (g) => edgeKeys(g, id).filter((key) => g.units.get(key).source);
          if (JSON.stringify(external(before)) !== JSON.stringify(external(after))) test.add(name);
        }
        if ([...rewired].some((dependency) => all.has(dependency))) check.add(name);
        for (const [dependency, depName] of changed) {
          if (!all.has(dependency)) continue;
          reached.add(depName);
          (direct.has(dependency) ? test : check).add(name);
        }
      }
    }
  }
  for (const name of test) check.delete(name);
  const unreached = [...new Set(changed.values())].filter((name) => !reached.has(name)).sort();
  return { test, check, unreached };
}

/** Every dependency table of a parsed Cargo.toml, per-target ones included. */
function dependencyTables(manifest) {
  return [manifest, ...Object.values(manifest.target ?? {})].flatMap((part) => [part.dependencies, part["dev-dependencies"], part["build-dependencies"]]).filter(Boolean);
}

/**
 * The crates a change of the root Cargo.toml reaches: those that inherit an entry of [workspace.dependencies] that changed.
 * `before` and `after` are the parsed root manifests, `members` is [{ name, manifest }] with the crates' own ones parsed.
 * Any other key that decides how a crate builds (patch, profile, lints, resolver) reaches every crate, so it is refused like
 * the paths of RUST_GLOBAL. The lists of members are read elsewhere.
 */
export function sharedManifestChange(before, after, members) {
  const differs = (a, b) => [...new Set([...Object.keys(a ?? {}), ...Object.keys(b ?? {})])].filter((k) => JSON.stringify(a?.[k]) !== JSON.stringify(b?.[k]));
  const elsewhere = new Set(["dependencies", "members", "exclude", "default-members"]);
  const global = [
    ...differs(before, after).filter((k) => k !== "workspace"),
    ...differs(before.workspace, after.workspace).filter((k) => !elsewhere.has(k)).map((k) => `workspace.${k}`),
  ];
  if (global.length) throw new Error(`Cargo.toml changes ${global.join(", ")}, which every crate builds with; define reviewed coverage for it before dispatch. CI cannot expand a diff to every unit`);
  const changed = differs(before.workspace?.dependencies, after.workspace?.dependencies);
  return new Set(members.filter(({ manifest }) => dependencyTables(manifest).some((table) => changed.some((name) => table[name]?.workspace === true))).map((m) => m.name));
}

/**
 * members: [{ name, dir, extraPaths?: string[] }]. Returns { all, test: name[], check: name[] }.
 * Every crate is its own Cargo workspace with its own Cargo.lock, so the lock, the manifest and the third-party packages a crate
 * compiles all live under its directory: a change there is a change to that crate.
 * `test`: a file under the crate's directory (or one of its `paths`, or a listed shared input) changed, or its gate config changed.
 * `check`: `dependents(test)` names it: it path-depends on a `test` crate, transitively, and must still compile. `dependents` comes from
 * scripts/ci/crate-workspaces.mjs reverseDependents over the manifests' path dependencies (injected: this file reads nothing).
 * `lockChecked` adds the crates that a changed third-party package reaches (lockChange).
 */
export function selectRust({ changedPaths, members, dependents = () => new Set(), configChanged = new Set(), lockChecked = new Set(), all = false }) {
  const names = members.map((m) => m.name).sort();
  if (all) {
    return { all: true, test: names, check: [] };
  }
  refuseGlobalExpansion(changedPaths, RUST_GLOBAL, "Rust");
  const memberNames = new Set(names);
  const test = new Set();
  if (changesPlanner(changedPaths) || changesCiHarness(changedPaths)) {
    // Planner and CI harness changes are covered by one smoke crate, without selecting the whole dependent graph.
    const fixture = "rightkit-chat-bridge";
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
  const check = [...new Set([...dependents([...test]), ...lockChecked])].filter((name) => memberNames.has(name) && !test.has(name)).sort();
  return { all: false, test: [...test].sort(), check };
}

/**
 * packages: [{ name, dir, deps: string[] }] (deps: workspace package names of any kind).
 * A changed package selects itself and everything that depends on it, transitively.
 */
export function selectNpm({ changedPaths, packages, all = false, lockImporters = null, workspaceCovered = false }) {
  const dirs = packages.map((p) => p.dir).sort();
  if (all) return { all: true, test: dirs };
  // A pnpm-lock.yaml change selects the packages whose locked closure changed (lockImporters, from changedPnpmImporters);
  // it stays a global input when that was not computed, when the config document changed, or when an importer that is not
  // a package unit (the root, a consumer fixture) changed.
  const units = new Set(dirs);
  const lockCovered = lockImporters && !lockImporters.config && [...lockImporters.dirs].every((dir) => units.has(dir));
  const covered = new Set([lockCovered && "pnpm-lock.yaml", workspaceCovered && "pnpm-workspace.yaml"]);
  refuseGlobalExpansion(changedPaths.filter((p) => !covered.has(p)), NPM_GLOBAL, "npm");
  const selected = new Set(packages.filter((pkg) => changedPaths.some((p) => !inert(p) && under(p, pkg.dir)) || (lockCovered && lockImporters.dirs.has(pkg.dir))).map((p) => p.name));
  for (let grew = true; grew;) {
    grew = false;
    for (const pkg of packages) {
      if (!selected.has(pkg.name) && pkg.deps.some((dep) => selected.has(dep))) { selected.add(pkg.name); grew = true; }
    }
  }
  // For planner and CI harness changes, use bounded smoke coverage without selecting the whole consumer graph.
  if (changesPlanner(changedPaths) || changesCiHarness(changedPaths)) {
    const fixture = "@rightkit/config";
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
 * `--if-present` lets a selected package without a `build` script pass (a plain-JS unit such as @rightkit/build-control-policy,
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

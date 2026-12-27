#!/usr/bin/env node
// Preflight: the cheap checks. Reads committed files only: no network, no cargo, no pnpm, no compile, no broker, no test run,
// no candidate generator. Seconds on any host, in any checkout, with or without node_modules. ci.yml runs it as the plan job's
// first check on each gate dispatch, so a red tree stops within a minute instead of after native shards. Run it locally on the exact
// commit before every push (rightkit#2199); no git hook runs it (docs/GATE-CONTRACT.md).
//
// Why (scan-gaps report, 2026-10-23): 555 of 1,455 hosted runs failed, and 144 of those failed on a rule that only reads
// files. The rules already existed, but as late refusals (rk-preflight, rk-npm-preflight, rightkit-dispatch, the hosted
// verify) for the one unit being published, minutes in. Preflight runs the same predicates first, for every unit.
//
// The rules that read any repository (eol-policy G04, file-url G12, retired-alias P11 and the app defects G13-G22), the export of
// the checked commit, the ratchet and the command line live in packages/release/app-check.mjs: @rightkit/release ships them as
// `rightkit-gate check` and `right-release check`, so an app runs the same check without a RightKit checkout. This file adds the
// rules that police RightKit itself, and is a thin caller of the rest (`--list` shows them in order):
//
//   consumer-recipe  G01  scripts/ci/consumer-recipes.mjs cargoRecipe: Cargo PK recipe inventory, exact hashes, exact version
//   npm-recipe       G01  scripts/ci/rk-npm-preflight.mjs npmRecipePolicy: npm PK recipe inventory, hashes, closure exception
//   npm-surface      G02  scripts/ci/npm-recipe-consumer.mjs validateRecipeEntry + validatePackedClosure on the source
//                         package.json: reviewed surface, importClosures and dependencies match the exports
//   version-pins     G03  scripts/ci/release-version-pins.mjs versionPinProblems: every hand-written copy of a unit's version
//   consumer-locks   G08  every tracked Cargo.lock (the root, each crate's own, ci/consumers/**, desktop-app-template, e2e-app, the example
//                         apps and the spikes) lists each path crate at its crates/<name>/Cargo.toml version: a sibling version bump leaves
//                         each dependent's lock stale (cargo --locked refuses a stale one: tauri-shell consumer-0-0, wv2-0_39, 2026-10-23;
//                         e2e-app at cargo-deny's fetch, rightkit#2174), and with each dependency that manifest always needs
//   published-contents-frozen G34  scripts/ci/published-contents.mjs: a push that changes a file a published crate's package ships, at
//                         that version, that moves a crate onto a published version, or that lowers one, is refused; "published" is
//                         either revision's feed, and crates pair by name so a moved folder is still checked (bogusyogi/orthic#36)
//   generated-docs   G10  scripts/generate-index.mjs --check: INDEX.md and docs/CAPABILITY-MAP.md match the committed sources, and the
//                         port matrix's MD and HTML are the rendering of its JSON (offline: reads manifests and the version feed only)
//   eol-pinned       G25  a tracked text file whose .gitattributes entry leaves eol to core.autocrlf: a Windows checkout writes CRLF into it,
//                         so a test or generator that compares or hashes its bytes fails only there (#1175, #1187). The repository pins
//                         `* text=auto eol=lf` once; this refuses a file that line no longer reaches
//   build-script-scope G35  scripts/ci/build-script-scope.mjs: a build.rs that runs git, climbs out of its crate or watches a path outside
//                         it is refused unless ci/build-script-scope.json records why it is safe, pinned to the script's sha256 (#2184)
//   class-a-coverage G36  scripts/ci/class-a-coverage.mjs: every Class B scan, test kind, proof and publish check has an entry in
//                         ci/class-a-coverage.json naming its Class A coverage, its residual and, for an expensive one, the probe first
//   consumer-copies  G38  every byte copy rightkit-sync.mjs syncConsumerCopies keeps under packages/build-control-policy/src equals its
//                         source in packages/release (three were about 1,000 lines stale, rightkit#2122)
//   breaking-version G39  scripts/ci/breaking-version.mjs: a changelog section newer than the published version that says Breaking needs a
//                         version a caret requirement on the published one does not take (0.y.z: a new y; x.y.z: a new x)
//   gate-table-twice     scripts/ci/gate-tables.mjs: .gate.toml writes the same table twice (two merges that each add one
//                         workspace meet without a conflict); the steps of one of the two would never run
//   tmpdir-realpath  G26  a test that passes its temp directory to realpath and also compares the unresolved directory: macOS answers
//                         /private/var/... for /var/... (outdated-command.test.mjs before #1187)
//   mandatory-floors P9   an entry of packages/release/ownership-mandatory-set.json whose registryMax differs from its min: the header
//                         says the two are one recorded version, raised together (F15, rightkit#2111)
//   node-tests-run   G42  scripts/ci/unrun-node-tests.mjs: a committed JavaScript test no .gate.toml step starts, or an npm package that
//                         can be published and has no gate workspace (468 of packages/release's 485 test files never ran)
//   release-size     G43  scripts/ci/release-size.mjs: packages/release above ci/release-size.json, a new right-release command, or a
//                         change that raises that limit; the tool only gets smaller
//
// Ratchet: ci/app-check-baseline.json (this checkout's) lists, per repository key (lowercased --repo basename; "rightkit" for
// this one), the identities `${rule}|${file}|${subject}` (no line numbers) of findings that exist today. A listed finding prints
// as KNOWN and does not fail; an unlisted one fails; a listed identity that is gone fails as STALE (the list only shrinks).
// An app that is checked from here and carries its own .rightkit/app-check-baseline.json uses that file instead (app-check.mjs).
// --print-baseline prints the current identities for a person to paste; preflight never writes the file.
//
// Not here yet: G07 (ignored tests) refuses rightkit-pdf and rightkit-credentials today, and its fix is a reviewed allowIgnored
// exemption, which preflight never authors. G06, G09, G11 and G13 need a parser.
//
// The rules come from this checkout's scripts; the content is the commit being checked. A FAIL line says what to change.
// Step 1 of docs/PIPELINE-ARCHITECTURE.md; invariants P1, P2, P3 and P9 there name the tests that hold it to this.
//
// Usage: node scripts/preflight.mjs [--repo <dir>] [--commit <rev> | --worktree] [--only <rule,...>] [--list] [--print-baseline]
//                                   [--baseline <file>]
//   --repo <dir>    the repository to check (default: this checkout)
//   --commit <rev>  the commit to check (default HEAD), exported with git ls-tree and cat-file: an uncommitted fix is not what is pushed.
//   --worktree      check what a compile would see instead: tracked and untracked, non-ignored files as they are on disk
//                   (written to a throwaway index, never the repository's own)
//   --print-baseline  print the JSON array of this repository's current finding identities and exit 0
//   --baseline <file> the ratchet file (default: the app's .rightkit/app-check-baseline.json, else ci/app-check-baseline.json of this checkout)
// Exit 0: every rule passed. 1: at least one FAIL. 2: preflight itself could not run.
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { RULES as APP_RULES, COMPILE_TIER_IDS, main as appCheckMain, readJson, readObjects, readText, runRules as runAppRules } from "../packages/release/app-check.mjs";
import { writePerformanceDiagnostic } from "../packages/release/performance-diagnostic.mjs";
import { cargoRecipe } from "./ci/consumer-recipes.mjs";
import { satisfies } from "./generate-index.mjs";
import { validatePackedClosure, validateRecipeEntry } from "./ci/npm-recipe-consumer.mjs";
import { npmRecipePolicy } from "./ci/rk-npm-preflight.mjs";
import { consumerRecipePolicy } from "./ci/rk-preflight.mjs";
import { versionPinProblems } from "./ci/release-version-pins.mjs";
import { frozenContentProblems, isOwnTestFile, moduleParents, publishedVersions } from "./ci/published-contents.mjs";
import { repeatedGateTables } from "./ci/gate-tables.mjs";
import { SIZE_FILE, releaseSizeProblems } from "./ci/release-size.mjs";
import { ungatedPackages, unrunNodeTests } from "./ci/unrun-node-tests.mjs";
import { loadTomlParse, rethrowIfTomlLoadError } from "../packages/release/toml-parser.mjs";
import { COMMAND_TABLE } from "../packages/release/command-table.mjs";
import { frozenManifestProblems, packageIdentity } from "./ci/published-manifest.mjs";
import { releaseSwitchReadProblems } from "./ci/release-switch-reads.mjs";
import { buildScriptScopeProblems } from "./ci/build-script-scope.mjs";
import { classACoverageProblems } from "./ci/class-a-coverage.mjs";
import { breakingVersionProblems } from "./ci/breaking-version.mjs";
import { missingLockEdges } from "./ci/lock-edges.mjs";
import { parseYaml } from "./ci/workflow-yaml.mjs";
import { PUBLISH_ROUTE_CHECKS } from "./ci/publish-preflight.mjs";
import { syncConsumerCopies } from "../packages/release/rightkit-sync.mjs";
import { generateOwnershipCatalog } from "../packages/release/ownership-catalog.mjs";

// What scripts that call preflight, and its tests, take from it (scripts/retire-rightkit-alias.mjs).
export { RETIRED_ALIAS_EXEMPT, applyBaseline, baselineKnown, cargoTestTargets, isGeneratedFile, retireAliasText } from "../packages/release/app-check.mjs";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
const listDirs = (root, rel) => { try { return fs.readdirSync(path.join(root, rel), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort(); } catch { return []; } };

/** `[package]` name, version and publish flag of a Cargo manifest (literal values only). */
export function cargoPackage(text) {
  const section = /^\[package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(text ?? "")?.[1] ?? "";
  const field = (name) => new RegExp(`^\\s*${name}\\s*=\\s*"([^"]*)"`, "m").exec(section)?.[1];
  return { name: field("name"), version: field("version"), publish: !/^\s*publish\s*=\s*false\b/m.test(section) };
}

/** crates/<dir>/Cargo.toml packages by crate name. */
function workspaceCrates(root) {
  const crates = new Map();
  for (const dir of listDirs(root, "crates")) {
    const pkg = cargoPackage(readText(root, `crates/${dir}/Cargo.toml`));
    if (pkg.name) crates.set(pkg.name, { ...pkg, dir: `crates/${dir}` });
  }
  return crates;
}

/** packages/<dir>/package.json manifests by package name. */
export function workspacePackages(root) {
  const packages = new Map();
  for (const dir of listDirs(root, "packages")) {
    const manifest = readJson(root, `packages/${dir}/package.json`);
    if (manifest?.name) packages.set(manifest.name, { manifest, dir: `packages/${dir}`, file: `packages/${dir}/package.json` });
  }
  return packages;
}

/** Path packages (no `source`) of a Cargo.lock: [{ name, version }]. */
export function lockPathPackages(text) {
  return String(text ?? "").split(/^\[\[package\]\]\s*$/m).slice(1).map((block) => ({
    name: /^name\s*=\s*"([^"]+)"/m.exec(block)?.[1],
    version: /^version\s*=\s*"([^"]+)"/m.exec(block)?.[1],
    source: /^source\s*=/m.test(block),
  })).filter((p) => p.name && p.version && !p.source);
}

/** Files of a cargo PK recipe directory with their sha256, the way cargoRecipe hashes them. */
function recipeFileHashes(root, unit) {
  const directory = path.join(root, "ci", "consumers", unit);
  const files = {};
  const visit = (dir) => {
    for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, ent.name);
      if (ent.isDirectory()) visit(full);
      else if (ent.isFile()) files[path.relative(directory, full).replaceAll("\\", "/")] = sha256(fs.readFileSync(full));
    }
  };
  try { visit(directory); } catch { return null; }
  return files;
}

/** What changed between the reviewed inventory and the committed recipe, file by file, with the hash to review. */
function inventoryDiff(reviewed = {}, actual = {}, prefix = "") {
  const lines = [];
  for (const file of [...new Set([...Object.keys(reviewed), ...Object.keys(actual)])].sort()) {
    if (reviewed[file] === actual[file]) continue;
    if (actual[file] === undefined) lines.push(`${prefix}${file}: listed in the inventory but not committed`);
    else if (reviewed[file] === undefined) lines.push(`${prefix}${file}: committed but not in the inventory (sha256 ${actual[file]})`);
    else lines.push(`${prefix}${file}: inventory ${reviewed[file].slice(0, 12)}…, committed ${actual[file]}`);
  }
  return lines;
}
// ---- rules: each returns [{ problem, fix? }] -----------------------------------------------------------------------------

/** Publishable units whose committed version is not the recorded published one (packages/release/rightkit-versions.json
 * `registry`): the next publication takes them, and it refuses a unit without a reviewed consumer recipe. Found from the
 * manifests, not from ci/consumer-recipes.json, so deleting a unit's inventory entry (and its recipe directory) cannot
 * take it out of the check. */
export function pendingPublication(root) {
  const registry = readJson(root, "packages/release/rightkit-versions.json")?.registry ?? {};
  const cargo = [...workspaceCrates(root)].filter(([name, c]) => c.publish && c.version && registry.cargo?.[name] !== c.version).map(([name]) => name);
  const npm = [...workspacePackages(root)].filter(([name, p]) => !p.manifest.private && p.manifest.version && registry.npm?.[name] !== p.manifest.version).map(([name]) => name);
  return { cargo: cargo.sort(), npm: npm.sort() };
}

/** Recipe coverage, explicit: every publishable unit has a reviewed recipe or is listed in ci/recipe-coverage.json
 * `uncovered` (with why). A new unit with neither, a listed unit that now has a recipe, or a listed name that is no
 * publishable unit each fails, so the list is exactly the units still without one and can only shrink by review. */
function coverageProblems(root, kind, publishable, covered) {
  const file = "ci/recipe-coverage.json";
  const listed = readJson(root, file)?.uncovered?.[kind] ?? {};
  const out = [];
  for (const unit of [...publishable].sort()) {
    if (!covered.has(unit) && !Object.hasOwn(listed, unit)) out.push({ problem: `${unit}: publishable but has no reviewed consumer recipe (ci/consumer-recipes.json ${kind}) and is not listed in ${file} uncovered.${kind}`, fix: `write and review its recipe, or list it in ${file} uncovered.${kind} with the reason` });
  }
  for (const unit of Object.keys(listed).sort()) {
    if (covered.has(unit)) out.push({ problem: `${unit}: listed in ${file} uncovered.${kind} but has a reviewed recipe`, fix: `remove it from ${file} uncovered.${kind}` });
    else if (!publishable.has(unit)) out.push({ problem: `${unit}: listed in ${file} uncovered.${kind} but no publishable ${kind === "cargo" ? "crate" : "package"} has that name`, fix: `remove it from ${file} uncovered.${kind}` });
  }
  return out;
}

// The recipe rules (G01) police RightKit's own publication; an app has no recipe inventory or version feed to check.
const hasRecipeInputs = (root) => fs.existsSync(path.join(root, "ci/consumer-recipes.json")) || fs.existsSync(path.join(root, "packages/release/rightkit-versions.json"));

function consumerRecipes({ root }) {
  if (!hasRecipeInputs(root)) return [];
  const inventory = readJson(root, "ci/consumer-recipes.json");
  const units = new Set([...Object.keys(inventory?.cargo ?? {}), ...listDirs(root, "ci/consumers").filter((d) => d.startsWith("rightkit-")), ...pendingPublication(root).cargo]);
  const out = [];
  for (const unit of [...units].sort()) {
    const result = consumerRecipePolicy(root, unit);
    if (result.ok) continue;
    const diff = inventoryDiff(inventory?.cargo?.[unit]?.files, recipeFileHashes(root, unit) ?? {}, "  ");
    out.push({ problem: `${unit}: ${result.reason}${diff.length ? `\n${diff.join("\n")}` : ""}`, fix: diff.length ? `review the recipe change, then set ci/consumer-recipes.json cargo.${unit}.files to the committed hashes above` : undefined });
  }
  const publishable = new Set([...workspaceCrates(root)].filter(([, c]) => c.publish).map(([name]) => name));
  const covered = new Set([...Object.keys(inventory?.cargo ?? {}), ...listDirs(root, "ci/consumers")]);
  return [...out, ...coverageProblems(root, "cargo", publishable, covered)];
}

function npmRecipes({ root }) {
  if (!hasRecipeInputs(root)) return [];
  const inventory = readJson(root, "ci/consumer-recipes.json");
  const out = [];
  const units = new Map(Object.entries(inventory?.npm ?? {}));
  for (const unit of pendingPublication(root).npm) if (!units.has(unit)) units.set(unit, {});
  for (const [unit, entry] of [...units].sort(([a], [b]) => a.localeCompare(b))) {
    const result = npmRecipePolicy(root, unit);
    if (result.ok) continue;
    const actual = Object.fromEntries(Object.keys(entry.files ?? {}).map((f) => { try { return [f, sha256(fs.readFileSync(path.join(root, f)))]; } catch { return [f, undefined]; } }).filter(([, h]) => h));
    const diff = inventoryDiff(entry.files, actual, "  ");
    out.push({ problem: `${unit}: ${result.reason}${diff.length ? `\n${diff.join("\n")}` : ""}`, fix: diff.length ? `review the recipe change, then set ci/consumer-recipes.json npm["${unit}"].files to the committed hashes above` : undefined });
  }
  const publishable = new Set([...workspacePackages(root)].filter(([, p]) => !p.manifest.private).map(([name]) => name));
  return [...out, ...coverageProblems(root, "npm", publishable, new Set(Object.keys(inventory?.npm ?? {})))];
}

/** Closure pins of a unit's direct dependencies that fall outside the range the unit declares (`workspace:` read as the
 *  workspace package's version, the way pnpm packs it). */
export function closurePinsOutsideRanges(manifest, entry, packages, pending = new Set()) {
  const out = [];
  const install = entry?.closure?.install ?? {};
  for (const field of ["dependencies", "optionalDependencies", "peerDependencies"]) for (const [dep, spec] of Object.entries(manifest[field] ?? {})) {
    const pin = install[dep];
    if (typeof pin !== "string") continue;
    let range = String(spec);
    const workspace = /^workspace:(.*)$/.exec(range);
    // waiting: the range starts at the sibling's own version in this tree, and that version is not published yet, so no
    // published version is inside it. It stops no build; the pin may name the tree's version already (scripts/ci/recipe-pins.mjs).
    const waiting = Boolean(workspace) && ["^", "~", "*", ""].includes(workspace[1]) && pending.has(dep);
    if (workspace) {
      const local = packages.get(dep)?.manifest?.version;
      if (!local) continue;
      const kind = workspace[1];
      range = kind === "^" || kind === "~" ? `${kind}${local}` : kind === "*" || kind === "" ? local : kind;
    }
    if (!range.split("||").some((alt) => satisfies(pin, alt.trim() || "*", "npm"))) out.push({ dep, pin, range, waiting });
  }
  return out;
}

/** The inputs are injectable only so g02SelfCheck can drive this exact loop with G02's frozen unit; preflight passes root. */
export function npmSurface({ root, inventory = readJson(root, "ci/consumer-recipes.json"), packages = workspacePackages(root), pending = new Set(pendingPublication(root).npm) }) {
  const out = [];
  // @rightkit/logs is the reviewed closure dependency, not a recipe-qualified unit (npm-recipe-consumer hasReviewedNpmEntry).
  for (const [unit, entry] of Object.entries(inventory?.npm ?? {}).sort()) {
    if (unit === "@rightkit/logs") continue;
    const pkg = packages.get(unit);
    if (!pkg) { out.push({ problem: `${unit}: listed in ci/consumer-recipes.json but no packages/*/package.json has that name` }); continue; }
    try {
      validateRecipeEntry(entry, unit);
      validatePackedClosure(pkg.manifest, entry, unit, pkg.manifest.version);
    } catch (error) {
      out.push({ problem: `${unit}: ${error.message}`, fix: `make ci/consumer-recipes.json npm["${unit}"] (surface, importClosures, closure) match ${pkg.file} exports and dependencies` });
    }
    // The consumer installs the closure's exact pins over the unit's own ranges, so a stale pin passes install and fails only
    // at import on the verify hosts (bogusyogi/orthic#36: agent-ui-approvals 0.2.2 needs platform-ui ^0.4.6 for ./countdown;
    // the closure pinned 0.4.1, and publish run 48393649888 failed on Windows).
    // Only a unit whose version is not yet published: its consumer runs at the next publish. A published unit's pins were
    // checked when it went out (83 stale pins across 22 recipes today, none of them blocking until that unit is bumped).
    if (!pending.has(unit)) continue;
    // A pin that waits on an unpublished sibling stops that unit's publish (publishPinProblems), not a build: with it here, no
    // workspace could build until the sibling was published, and nothing could be published without a build (23 December 2026).
    out.push(...closurePinProblems(unit, pkg, entry, packages, pending).filter((p) => !p.waiting));
  }
  return out;
}

/** npm-surface's G02 problems for one unit: each closure pin outside the range the unit declares. */
export function closurePinProblems(unit, pkg, entry, packages, pending = new Set()) {
  return closurePinsOutsideRanges(pkg.manifest, entry, packages, pending).map(({ dep, pin, range, waiting }) => ({
    problem: `${unit}: reviewed closure pins ${dep} ${pin}, outside the ${range} that ${pkg.file} declares`,
    fix: waiting
      ? `pin ${dep} ${packages.get(dep).manifest.version}, the version in this tree (node scripts/ci/recipe-pins.mjs raises every such pin; ${dep} must still be on npm before ${unit} is published)`
      : `pin ${dep} in ci/consumer-recipes.json npm["${unit}"].closure.install and ci/consumers/npm/*/package.json to a published version inside ${range}`,
    waiting,
  }));
}

/** Every closure-pin problem of one unit about to be published, the waiting ones included: its consumer would install a
 *  sibling older than the range it declares. Each publish route asks this of each unit before it packs (scripts/ci/publish-pins.mjs). */
export function publishPinProblems({ root, unit, inventory = readJson(root, "ci/consumer-recipes.json"), packages = workspacePackages(root), pending = new Set(pendingPublication(root).npm) }) {
  const pkg = packages.get(unit), entry = inventory?.npm?.[unit];
  return pkg && entry ? closurePinProblems(unit, pkg, entry, packages, pending) : [];
}

// G02's own failure, frozen (bogusyogi/orthic#36 proposal 32): @rightkit/agent-ui-approvals 0.2.2's real inputs at
// 24a8852e7^1, main just before #2189. Publish run 48393649888 failed its Windows verify on the closure's six stale direct
// pins. Frozen because the repository has moved on and CI checks out without history.
export const G02_FROZEN = Object.freeze({
  unit: "@rightkit/agent-ui-approvals",
  manifest: {
    name: "@rightkit/agent-ui-approvals",
    version: "0.2.2",
    dependencies: {
      "@rightkit/app-update": "workspace:^", "@rightkit/mail-ui": "workspace:^", "@rightkit/platform-ui": "workspace:^",
      "@rightkit/react-shell": "workspace:^", "@rightkit/settings-ui": "workspace:^", "@rightkit/system-ui": "workspace:^",
      "@tauri-apps/api": "^2.12.4", "lucide-react": "^1.57.0",
    },
    peerDependencies: { react: ">=18 <21" },
  },
  siblings: {
    "@rightkit/app-update": "0.4.9", "@rightkit/mail-ui": "0.2.2", "@rightkit/platform-ui": "0.4.6",
    "@rightkit/react-shell": "0.7.10", "@rightkit/settings-ui": "0.7.9", "@rightkit/system-ui": "0.2.2",
  },
  before: {
    react: "19.3.1", "react-dom": "19.3.1", "@rightkit/ci": "0.3.2", "@rightkit/logs": "0.1.6",
    "@rightkit/app-update": "0.4.4", "@rightkit/mail-ui": "0.2.1", "@rightkit/platform-ui": "0.4.1",
    "@rightkit/react-shell": "0.7.4", "@rightkit/settings-ui": "0.7.2", "@rightkit/system-ui": "0.2.1",
  },
  after: {
    react: "19.3.1", "react-dom": "19.3.1", "@rightkit/ci": "0.3.2", "@rightkit/logs": "0.1.6",
    "@rightkit/app-update": "0.4.9", "@rightkit/mail-ui": "0.2.2", "@rightkit/platform-ui": "0.4.6",
    "@rightkit/react-shell": "0.7.10", "@rightkit/settings-ui": "0.7.9", "@rightkit/system-ui": "0.2.2",
  },
  refused: [
    "@rightkit/app-update 0.4.4", "@rightkit/mail-ui 0.2.1", "@rightkit/platform-ui 0.4.1",
    "@rightkit/react-shell 0.7.4", "@rightkit/settings-ui 0.7.2", "@rightkit/system-ui 0.2.1",
  ],
});

/** G02 checks itself on the failure it exists for: npm-surface's own pin check must refuse the frozen pre-fix closure with
 *  exactly its six stale pins, and accept the closure #2189 landed. A weakened or removed check fails preflight here. */
export function g02SelfCheck({ surface = npmSurface } = {}) {
  const f = G02_FROZEN;
  const pkg = { manifest: f.manifest, file: "packages/agent-ui-approvals/package.json" };
  const packages = new Map([[f.unit, pkg], ...Object.entries(f.siblings).map(([name, version]) => [name, { manifest: { name, version } }])]);
  // npm-surface itself runs on the frozen unit, so deleting its closurePinProblems call, or skipping the unit, fails here too.
  // The frozen entry has no surface, so the recipe validators' own problems are dropped; only the closure-pin problems count.
  const pins = (install) => surface({ root: null, inventory: { npm: { [f.unit]: { closure: { install } } } }, packages, pending: new Set([f.unit]) })
    .filter((p) => p.problem.includes(": reviewed closure pins ")).map((p) => / pins (\S+ \S+),/.exec(p.problem)[1]).sort();
  const out = [];
  const refused = pins(f.before);
  if (JSON.stringify(refused) !== JSON.stringify([...f.refused].sort())) {
    out.push({ problem: `npm-surface no longer refuses agent-ui-approvals 0.2.2's six stale closure pins (publish run 48393649888): it refused ${refused.length ? refused.join(", ") : "nothing"}`, fix: "restore the closure-pin check in npm-surface (closurePinProblems / closurePinsOutsideRanges); G02 exists for this case" });
  }
  const accepted = pins(f.after);
  if (accepted.length) out.push({ problem: `npm-surface refuses the closure #2189 landed for agent-ui-approvals 0.2.2: ${accepted.join(", ")}`, fix: "the closure-pin check refuses pins inside the declared ranges; fix closurePinsOutsideRanges" });
  return out;
}

function versionPins({ root }) {
  const out = [];
  const units = [
    ...[...workspacePackages(root)].filter(([, p]) => !p.manifest.private).map(([name]) => name),
    ...[...workspaceCrates(root)].filter(([name, c]) => c.publish && fs.existsSync(path.join(root, "ci", "consumers", name, "Cargo.toml"))).map(([name]) => name),
  ].sort();
  for (const unit of units) for (const problem of versionPinProblems(root, unit)) out.push({ problem: `${unit}: ${problem}` });
  // versionPinProblems checks a version-bound dispatch exception for npm units only; a crate's goes stale the same way
  // (rightkit-automation 0.6.0 -> 0.6.1, 0b1041fc). release-version-pins.mjs is digest-pinned by the dispatcher, so the crate
  // half lives here rather than in that file.
  const crates = workspaceCrates(root);
  for (const [unit, exception] of Object.entries(readJson(root, "ci/rk-pipeline.json")?.dispatch?.exceptions ?? {})) {
    const crate = crates.get(unit);
    if (crate?.version && exception?.version !== crate.version) {
      out.push({ problem: `${unit}: ci/rk-pipeline.json dispatch.exceptions["${unit}"].version is ${JSON.stringify(exception?.version)} but ${crate.dir}/Cargo.toml is ${crate.version}; the exception no longer applies`, fix: `if ${unit} ${crate.version} still needs it (re-read its reason), set its version to "${crate.version}"; otherwise remove the entry` });
    }
  }
  return out;
}

// Every locked workspace in the repository: the root, each crate's own lock, the consumers, desktop-app-template, e2e-app, the crates'
// example apps and the spikes. A gate discovers the locked workspaces it scans (e2e-app's stale lock failed rightkit#2174's cargo-deny at
// `cargo fetch --locked`), and one left stale trips the next lane that builds it, so none is exempt (bogusyogi/orthic#36, 12:24 UTC item 4).
const LOCKED_BUILDS = /(?:^|\/)Cargo\.lock$/;

function consumerLocks({ root, files }) {
  const crates = workspaceCrates(root);
  const locks = files.filter((f) => LOCKED_BUILDS.test(f));
  const out = [];
  for (const lock of locks) {
    for (const pkg of lockPathPackages(readText(root, lock))) {
      const crate = crates.get(pkg.name);
      if (crate?.version && crate.version !== pkg.version) {
        out.push({ problem: `${lock} lists ${pkg.name} ${pkg.version} but ${crate.dir}/Cargo.toml is ${crate.version} (cargo --locked refuses to update it)`, fix: `set version = "${crate.version}" in the ${pkg.name} [[package]] entry of ${lock} (a path package: no registry change), or regenerate that lock in ${path.posix.dirname(lock)}; every crate that path-depends on ${pkg.name} owns its own lock and needs the same bump` });
      }
    }
    const manifestOf = (name) => (crates.has(name) ? readText(root, `${crates.get(name).dir}/Cargo.toml`) : null);
    for (const { name, missing } of missingLockEdges(readText(root, lock), manifestOf)) {
      out.push({ problem: `${lock} lists ${name} without ${missing.join(", ")}, which ${crates.get(name).dir}/Cargo.toml requires (cargo --locked refuses to update it)`, fix: `add ${missing.join(", ")} to the dependencies of the ${name} [[package]] entry of ${lock}, with a [[package]] entry for each one the lock does not have yet, or regenerate that lock in ${path.posix.dirname(lock)}` });
    }
  }
  return out;
}

function generatedDocs({ root, files }) {
  // Only a repository that carries the generator (RightKit) has generated docs to compare.
  if (!files.includes("scripts/generate-index.mjs")) return [];
  const r = spawnSync(process.execPath, [path.join(REPO, "scripts", "generate-index.mjs"), "--check", "--root", root], { encoding: "utf8" });
  if (r.status === 0) return [];
  const drift = `${r.stdout}${r.stderr}`.split("\n").filter((l) => l.startsWith("DRIFT")).map((l) => l.replace(/^DRIFT /, ""));
  return [{ problem: drift.length ? drift.join("; ") : `scripts/generate-index.mjs --check failed: ${(r.stderr || r.stdout).trim()}`, fix: "node scripts/generate-index.mjs, then commit INDEX.md, docs/CAPABILITY-MAP.md and, for a port matrix drift, docs/PORT-MATRIX.md, docs/port-matrix.html and docs/port-matrix.json" }];
}

// APP-BOUNDARY.md: behavior modules extracted from the legacy desktop wrappers
// must remain usable without product copy, visual tokens or a rendered layout.
const SHARED_BEHAVIOR = new Set([
  "packages/workspace-ui/src/models/calendar.ts",
  "packages/workspace-ui/src/models/calendarNav.ts",
  "packages/workspace-ui/src/models/contacts.ts",
  "packages/workspace-ui/src/models/drive.ts",
  "packages/workspace-ui/src/models/index.ts",
  "packages/workspace-ui/src/models/labels.ts",
  "packages/workspace-ui/src/models/meet.ts",
  "packages/workspace-ui/src/models/tasks.ts",
  "packages/mail-ui/src/models/inboxParts.ts",
  "packages/mail-ui/src/models/mailActions.ts",
  "packages/mail-ui/src/models/settingsBackends.ts",
  "packages/mail-ui/src/models/useAccountSettings.ts",
  "packages/mail-ui/src/models/useAccountSwitcher.ts",
  "packages/mail-ui/src/models/useAliasSignatureDraft.ts",
  "packages/mail-ui/src/models/useAppSettings.ts",
  "packages/mail-ui/src/models/useAppSwitcher.ts",
  "packages/mail-ui/src/models/useAttachmentPdfPreview.ts",
  "packages/mail-ui/src/models/useAttachmentPreview.ts",
  "packages/mail-ui/src/models/useComposeEditor.ts",
  "packages/mail-ui/src/models/useComposeModel.ts",
  "packages/mail-ui/src/models/useFindBar.ts",
  "packages/mail-ui/src/models/useHeldWork.ts",
  "packages/mail-ui/src/models/useInboxModel.ts",
  "packages/mail-ui/src/models/useMailApp.ts",
  "packages/mail-ui/src/models/useMailOverlays.ts",
  "packages/mail-ui/src/models/useMailSearchBox.ts",
  "packages/mail-ui/src/models/useMailSettings.ts",
  "packages/mail-ui/src/models/useMailShortcuts.ts",
  "packages/mail-ui/src/models/useMailSidebar.ts",
  "packages/mail-ui/src/models/useMessageMenu.ts",
  "packages/mail-ui/src/models/usePrivacySettings.ts",
  "packages/mail-ui/src/models/useReaderMessage.ts",
  "packages/mail-ui/src/models/useReaderToolbar.ts",
  "packages/mail-ui/src/models/useReaderView.ts",
  "packages/mail-ui/src/models/useRecipientField.ts",
  "packages/mail-ui/src/models/useThreadRow.ts",
  "packages/workspace-ui/src/lib/calendarLayout.ts",
  "packages/workspace-ui/src/lib/driveFiles.ts",
  "packages/workspace-ui/src/lib/meet.ts",
  "packages/workspace-ui/src/lib/contactEditor.ts",
  "packages/workspace-ui/src/lib/latest.ts",
  "packages/workspace-ui/src/lib/html.ts",
  "packages/mail-ui/src/lib/reportFailure.ts",
  "packages/mail-ui/src/lib/host.ts",
  "packages/mail-ui/src/lib/labels.ts",
  "packages/mail-ui/src/lib/ipc/held.ts",
  "packages/mail-ui/src/components/EmailFrame.tsx",
  "packages/mail-ui/src/components/HeldWorkBar.tsx",
  "packages/mail-ui/src/components/HeldWorkDialog.tsx",
  "packages/agent-ui-approvals/src/approvals/hooks/useApprovalCardModel.ts",
  "packages/agent-ui-approvals/src/approvals/hooks/useAgentsSettingsModel.ts",
  "packages/agent-ui-approvals/src/approvals/lib/approvalQueue.ts",
  "packages/agent-ui-approvals/src/approvals/lib/agentLabels.ts",
  "packages/mail-ui/src/lib/theme.ts",
  "packages/mail-ui/src/views/useComposeSettingsModel.ts",
  "packages/mail-ui/src/views/useSidebarModel.ts",
  "packages/mail-ui/src/views/useStorageSettingsModel.ts",
  "packages/video-ui/src/app/hooks/recentProjects.ts",
  "packages/video-ui/src/app/hooks/useProgress.ts",
  "packages/video-ui/src/app/hooks/useVideoAssembly.ts",
  "packages/video-ui/src/app/hooks/useVideoAssets.ts",
  "packages/video-ui/src/app/hooks/useVideoBatchDelivery.ts",
  "packages/video-ui/src/app/hooks/useVideoBundleExport.ts",
  "packages/video-ui/src/app/hooks/useVideoExports.ts",
  "packages/video-ui/src/app/hooks/useVideoPrompt.ts",
  "packages/video-ui/src/app/hooks/useVideoSources.ts",
  "packages/video-ui/src/app/hooks/useVideoFramingReview.ts",
  "packages/video-ui/src/app/hooks/useVideoHome.ts",
  "packages/video-ui/src/app/hooks/useVideoPhrases.ts",
  "packages/video-ui/src/app/hooks/useVideoProjects.ts",
  "packages/video-ui/src/app/hooks/useVideoRecipeLibrary.ts",
  "packages/video-ui/src/app/hooks/useVideoRecipe.ts",
  "packages/video-ui/src/app/hooks/useVideoRetention.ts",
  "packages/video-ui/src/app/hooks/useVideoSettings.ts",
  "packages/video-ui/src/app/hooks/useVideoShorts.ts",
  "packages/video-ui/src/app/hooks/useVideoWorkspace.ts",
  "packages/video-ui/src/app/lib/progressViewModel.ts",
  "packages/video-ui/src/workspace.ts",
  "packages/video-ui/src/editor/useVideoTimelineEditor.ts",
  "packages/video-ui/src/editor/colour.ts",
  "packages/video-ui/src/editor/useColourGrade.ts",
  "packages/video-ui/src/editor/gesture.ts",
  "packages/video-ui/src/editor/useTimelineGestures.ts",
  "packages/video-ui/src/editor/useClipMedia.ts",
  "packages/video-ui/src/editor/transcript.ts",
  "packages/video-ui/src/editor/useTranscriptEditor.ts",
  "packages/video-ui/src/editor/inspector.ts",
  "packages/video-ui/src/editor/useInspectorDrafts.ts",
  "packages/video-ui/src/editor/commit.ts",
  "packages/video-ui/src/editor/changes.ts",
  "packages/video-ui/src/editor/useChangeReview.ts",
  "packages/video-ui/src/editor/caption.ts",
  "packages/video-ui/src/editor/useCaptionCorrections.ts",
  "packages/video-ui/src/hooks/usePlayback.ts",
  "packages/video-ui/src/hooks/useRangePlayback.ts",
  "packages/video-ui/src/lib/projectCard.ts",
  "packages/video-ui/src/app/demo/view.ts",
  "packages/video-ui/src/lib/renderCard.ts",
  "packages/video-ui/src/lib/retention.ts",
  "packages/video-ui/src/lib/presets.ts",
  "packages/video-ui/src/lib/readiness.ts",
]);
const PRODUCT_NAME = /\b(?:HeardRight|ViewRight|Pulse|CodeRight|GenRight|CutRight|ScrapeRight|MailRight|PostRight)\b/;
const PRODUCT_CLASS = /["'`](?:hr|vr|cr|gr|sr|mr|pr|pulse)-[a-z][\w-]*/i;
const COLOR_LITERAL = /["'`]\s*(?:#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})\b|(?:rgba?|hsla?|oklch|oklab)\s*\()/i;

function sharedBehaviorPresentation({ root, files }) {
  const findings = [];
  for (const file of files) {
    if (!SHARED_BEHAVIOR.has(file)) continue;
    const lines = (readText(root, file) ?? "").split("\n");
    for (const [index, line] of lines.entries()) {
      if (PRODUCT_NAME.test(line) || PRODUCT_CLASS.test(line) || COLOR_LITERAL.test(line)) {
        findings.push({
          file,
          problem: `${file}:${index + 1} contains a product name, app-prefixed class or literal color in shared behavior`,
          fix: "supply presentation through app composition, callbacks or theme tokens",
        });
      }
    }
  }
  return findings;
}

// ---- G25 and G26: bugs that only a Windows or macOS runner showed, found from files alone ----------------------------------------
// Both police RightKit's own tree (they switch on scripts/preflight.mjs being committed), so an app checked from here stays quiet.

// git's repository-location variables are dropped from the git call (packages/release/app-check.mjs does the same): a hook runs
// with some of them set, and `--repo` must mean the repository it names.
const GIT_LOCATION = /^GIT_(?:DIR|WORK_TREE|INDEX_FILE|COMMON_DIR|PREFIX|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|NAMESPACE)$/i;
const gitEnv = () => Object.fromEntries(Object.entries(process.env).filter(([key]) => !GIT_LOCATION.test(key)));
const RIGHTKIT_TREE = "scripts/preflight.mjs";
const VENDORED_OR_INSTALLED = /(^|\/)(node_modules|vendor|target)\//;

/** git's own test for "this is not text" (convert.c convert_is_binary): a NUL, a lone CR, or mostly non-printable bytes. */
export function looksBinary(bytes) {
  let printable = 0, nonprintable = 0, nul = 0, loneCr = 0;
  for (let i = 0; i < bytes.length; i++) {
    const c = bytes[i];
    if (c === 13) { if (bytes[i + 1] === 10) i++; else loneCr++; continue; }
    if (c === 10) continue;
    if (c === 127) nonprintable++;
    else if (c < 32) {
      if (c === 8 || c === 9 || c === 12 || c === 27) printable++;
      else { if (c === 0) nul++; nonprintable++; }
    } else printable++;
  }
  if (bytes.length > 0 && bytes[bytes.length - 1] === 26) nonprintable--; // a trailing ^Z is not counted
  return loneCr > 0 || nul > 0 || (printable >> 7) < nonprintable;
}

/** G25: a Windows checkout (core.autocrlf=true, the default of Git for Windows and of the hosted runners) writes CRLF into every
 * text file whose .gitattributes entry leaves `eol` unset. A test that compares such a file byte for byte, or a generator that
 * hashes it, passes on Linux and macOS and fails only there (docs/RELEASE-EXPORTS.md in release-exports.test.mjs, #1187; the Swift
 * Right Suite API projection of #1175, which scripts/gen-suite-api.mjs compares strictly and .gitattributes did not list). The
 * repository pins `* text=auto eol=lf` once; this refuses a text file that line no longer reaches. `-text` (bytes kept as
 * committed) and `eol=crlf` (a .bat or .cmd) are pinned too: git converts nothing on any host, or the same thing on every host. */
function eolPinned({ root, files, repo = REPO }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const paths = files.filter((f) => !/(^|\/)node_modules\//.test(f)); // vendored trees stay in: their bytes are the ones that get hashed
  const r = spawnSync("git", ["--work-tree", root, "check-attr", "-z", "--stdin", "text", "eol"], { cwd: repo, env: gitEnv(), input: paths.join("\0"), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (r.error || r.status !== 0) throw new Error(`git check-attr failed: ${r.error?.message ?? r.stderr.trim()}`);
  const fields = r.stdout.split("\0");
  const seen = new Map();
  for (let i = 0; i + 2 < fields.length; i += 3) seen.set(fields[i], { ...seen.get(fields[i]), [fields[i + 1]]: fields[i + 2] });
  const loose = [];
  for (const [file, a] of seen) {
    if (a.text === "unset" || a.eol === "lf" || a.eol === "crlf") continue;
    let bytes;
    try { bytes = fs.readFileSync(path.join(root, file)); } catch { continue; } // a submodule directory
    // Nothing to convert in a file without a line break (git's i/none), or in a binary one.
    if (bytes.includes(10) && !looksBinary(bytes)) loose.push(file);
  }
  if (!loose.length) return [];
  loose.sort();
  return [{
    problem: `${loose.length} tracked text file(s) have no pinned line ending: .gitattributes leaves eol to core.autocrlf, so a Windows checkout writes CRLF and a byte-for-byte comparison or hash of them fails there (${loose.slice(0, 5).join(", ")}${loose.length > 5 ? `, and ${loose.length - 5} more` : ""})`,
    fix: "make `* text=auto eol=lf` the first line of .gitattributes again, or give the file its own entry: `text eol=lf`, `-text` when its bytes must stay as committed, `eol=crlf` for a .bat or .cmd",
  }];
}

// G26 reads test files with a small scanner: strings, template literals, comments and regex literals are skipped, and each
// identifier is reported with the callee of every call that encloses it.
function skipQuoted(text, at) {
  const quote = text[at];
  let i = at + 1;
  while (i < text.length && text[i] !== quote) {
    if (text[i] === "\\") i++;
    else if (quote === "`" && text[i] === "$" && text[i + 1] === "{") {
      let depth = 1;
      for (i += 2; i < text.length && depth; i++) {
        if (text[i] === "{") depth++;
        else if (text[i] === "}") depth--;
        else if (text[i] === "`" || text[i] === '"' || text[i] === "'") i = skipQuoted(text, i) - 1;
      }
      i--;
    } else if (quote !== "`" && text[i] === "\n") return i;
    i++;
  }
  return i + 1;
}
function skipRegex(text, at) {
  let i = at + 1, inClass = false;
  for (; i < text.length && text[i] !== "\n"; i++) {
    if (text[i] === "\\") i++;
    else if (text[i] === "[") inClass = true;
    else if (text[i] === "]") inClass = false;
    else if (text[i] === "/" && !inClass) return i + 1;
  }
  return at + 1;
}
function* identifiersWithCallers(text) {
  const callers = [];
  let last = "";
  for (let i = 0; i < text.length;) {
    const c = text[i];
    if (c === "/" && text[i + 1] === "/") { while (i < text.length && text[i] !== "\n") i++; continue; }
    if (c === "/" && text[i + 1] === "*") { const end = text.indexOf("*/", i + 2); i = end < 0 ? text.length : end + 2; continue; }
    if (c === '"' || c === "'" || c === "`") { i = skipQuoted(text, i); last = '"'; continue; }
    if (c === "/" && (last === "" || "(,=:[!&|?{};".includes(last))) { i = skipRegex(text, i); last = "/"; continue; }
    if (/[A-Za-z_$]/.test(c)) {
      let j = i + 1;
      while (j < text.length && /[\w$]/.test(text[j])) j++;
      yield { name: text.slice(i, j), at: i, property: text[i - 1] === "." || /^\s*:/.test(text.slice(j, j + 8)), callers: callers.slice() };
      last = "a";
      i = j;
      continue;
    }
    if (c === "(") callers.push(/([\w$.]+)\s*$/.exec(text.slice(Math.max(0, i - 80), i))?.[1] ?? "");
    else if (c === ")") callers.pop();
    if (!/\s/.test(c)) last = c;
    i++;
  }
}

const PATH_BUILDERS = new Set(["path.join", "path.resolve", "path.posix.join", "path.win32.join", "join", "resolve"]);
const ASSERT_EQUALITY = /^assert(?:\.strict)?\.(?:equal|strictEqual|deepEqual|deepStrictEqual|notEqual|notStrictEqual|notDeepEqual|notDeepStrictEqual)$/;
const TEST_FILE = /\.test\.(?:mjs|cjs|js|mts|ts)$/;
const TEST_START = /^[ \t]*(?:test|it)(?:\.\w+)?\(/gm;
const escapeRegExp = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** G26: macOS puts os.tmpdir() behind the /var -> /private/var symlink, so code that answers real paths (realpathSync, a child's
 * cwd) answers /private/var/... for a directory the test built as /var/.... A test that already resolves its temp directory in one
 * place (`realpathSync(app)`, to compare a child's cwd) knows this; if the same test also puts that unresolved directory into an
 * expected path (`assert.equal(found, path.join(app, ...))`), the comparison fails on the Mac only (outdated-command.test.mjs
 * before #1187). Decided per test() block from the file alone: an unresolved temp directory in a test that never resolves it, or
 * one compared only with what the code echoes back, is correct and is not reported. */
function gateTableTwice({ root, files }) {
  return repeatedGateTables(readText(root, ".gate.toml") ?? "").map((problem) => ({ file: ".gate.toml", subject: "table", problem }));
}

function tmpdirRealpath({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const out = [];
  for (const file of files) {
    if (!TEST_FILE.test(file) || VENDORED_OR_INSTALLED.test(file)) continue;
    const text = readText(root, file);
    if (!text || !text.includes("realpath")) continue;
    const starts = [...text.matchAll(TEST_START)].map((m) => m.index);
    for (let k = 0; k < starts.length; k++) {
      const block = text.slice(starts[k], starts[k + 1] ?? text.length);
      const resolved = new Set([...block.matchAll(/\brealpath(?:Sync)?(?:\.native)?\(\s*([A-Za-z_$][\w$]*)\s*\)/g)].map((m) => m[1]));
      for (const name of resolved) {
        // Bound in this test straight from a temp-directory creator (mkdtemp*, tempDir, tmp, scratch...), not already resolved: a path
        // derived from another call is not a temp root, and whether that call resolves it is not decidable from here.
        if (!new RegExp(`(?:const|let)\\s+${escapeRegExp(name)}\\s*=\\s*(?=\\S)(?!(?:await\\s+)?(?:\\w+\\.)*realpath)(?:await\\s+)?(?:\\w+\\.)*(?:mkdtemp|temp|tmp|scratch|withTemp)\\w*\\s*\\(`).test(block)) continue;
        const use = [...identifiersWithCallers(block)].find((u) => {
          if (u.name !== name || u.property) return false;
          let depth = u.callers.length - 1;
          while (depth >= 0 && PATH_BUILDERS.has(u.callers[depth])) depth--;
          return depth >= 0 && ASSERT_EQUALITY.test(u.callers[depth]);
        });
        if (!use) continue;
        const line = text.slice(0, starts[k] + use.at).split("\n").length;
        out.push({ file, subject: name, problem: `${file}:${line} compares ${name}, a temp directory this test keeps unresolved, although the same test passes ${name} to realpath: macOS reports os.tmpdir() as /var/..., and the code under test answers its real path /private/var/..., so the comparison fails there`, fix: `bind ${name} to realpathSync(...) where the test creates it, so every path built from it is already a real path` });
      }
    }
  }
  return out;
}

// G27: a version the registry already serves stays accepted while a newer one is staged. The feed lists what is published
// (registry), what is staged and what older published versions installs may still carry (legacy); dropping a published
// version from legacy while staging its successor fails right-suite-contract inside the full packages/release suite, which
// first runs minutes into a native verify (rightkit#1188 dropped @rightkit/qa-chrome 0.1.11; #1190). Same rule, files only.
const semverParts = (v) => String(v).split(/[.+-]/).slice(0, 3).map((n) => Number.parseInt(n, 10) || 0);
const VERSION = /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/;
/** Why a version feed is not the shape G27 reads: [] when it is. An empty or array-shaped feed is a problem, never "nothing to check". */
export function feedShapeProblems(feed) {
  const out = [];
  const plain = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
  if (!plain(feed)) return ["the feed is not a JSON object"];
  if (!plain(feed.registry)) out.push("registry is missing or not an object");
  else for (const r of ["npm", "cargo"]) {
    if (!plain(feed.registry[r])) { out.push(`registry.${r} is missing or not an object`); continue; }
    for (const [n, v] of Object.entries(feed.registry[r])) if (typeof v !== "string" || !VERSION.test(v)) out.push(`registry.${r}["${n}"] is not a version string`);
  }
  for (const k of ["stagedNpm", "stagedCargo"]) {
    if (!plain(feed[k])) { out.push(`${k} is missing or not an object`); continue; }
    for (const [n, v] of Object.entries(feed[k])) if (typeof v !== "string" || !VERSION.test(v)) out.push(`${k}["${n}"] is not a version string`);
  }
  for (const k of ["legacyNpm", "legacyCargo"]) {
    if (!plain(feed[k])) { out.push(`${k} is missing or not an object`); continue; }
    for (const [n, v] of Object.entries(feed[k])) if (!Array.isArray(v) || v.some((x) => typeof x !== "string" || !VERSION.test(x))) out.push(`${k}["${n}"] is not an array of version strings`);
  }
  return out;
}
const olderThan = (a, b) => { const x = semverParts(a), y = semverParts(b); for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] < y[i]; return false; };
function feedLegacy({ root, files = [] }) {
  const out = [];
  if (!files.includes(RIGHTKIT_TREE)) return out; // an app has no version feed
  const feed = readJson(root, "packages/release/rightkit-versions.json");
  // A feed that cannot be read is not a clean feed: without it no rollout check can run (simulation A4.05 found the silent pass).
  if (!feed || typeof feed !== "object") return [{ subject: "rightkit-versions.json", problem: "packages/release/rightkit-versions.json is missing or not valid JSON, so the published/staged/legacy rollout check cannot run", fix: "restore the feed (valid JSON with registry, stagedNpm/stagedCargo and legacyNpm/legacyCargo)" }];
  const shape = feedShapeProblems(feed);
  if (shape.length) return shape.map((problem) => ({ subject: "rightkit-versions.json", problem: `packages/release/rightkit-versions.json: ${problem}; the rollout check cannot run on this shape`, fix: "restore the feed's shape: registry.npm/registry.cargo (name → version), stagedNpm/stagedCargo (name → version), legacyNpm/legacyCargo (name → [versions])" }));
  for (const [registry, stagedKey, legacyKey] of [["npm", "stagedNpm", "legacyNpm"], ["cargo", "stagedCargo", "legacyCargo"]]) {
    for (const [name, published] of Object.entries(feed.registry?.[registry] ?? {})) {
      const staged = feed[stagedKey]?.[name];
      if (!staged || !olderThan(published, staged)) continue;
      if (!(feed[legacyKey]?.[name] ?? []).includes(published)) {
        out.push({ subject: name, problem: `packages/release/rightkit-versions.json: ${name} ${published} is published (registry.${registry}) and ${staged} is staged (${stagedKey}), but ${legacyKey}["${name}"] does not list ${published}; installs still carrying ${published} would be refused`, fix: `add "${published}" to ${legacyKey}["${name}"] in packages/release/rightkit-versions.json and its byte-identical copy packages/build-control-policy/src/ownership-session-versions.json` });
      }
    }
  }
  return out;
}

/** G29: a published crate's manifest is frozen at its version (scripts/ci/published-manifest.mjs). Compares the push's base (RK_PUSH_BEFORE, else the
 * merge base with origin/main) with the checked commit: a crate whose RightKit requirements changed, directly or through the root's
 * [workspace.dependencies], while it kept a version the feed records as published, is refused. */
function rangeGit(repo) {
  const run = (args, input) => spawnSync("git", args, { cwd: repo, env: gitEnv(), input, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  const one = (args) => { const r = run(args); return r.status === 0 ? r.stdout.trim() : null; };
  // A git path listing, NUL-split so git never quotes a path. A failed listing must not read as "nothing changed", and a path with a
  // line break would shift the line-based batch reads below onto the wrong file, so both refuse.
  const list = (args) => {
    const r = run([args[0], "-z", ...args.slice(1)]); // before any "--", after which -z would be a path
    if (r.status !== 0) throw new Error(`git ${args.join(" ")} failed`);
    const paths = r.stdout.split("\0").filter(Boolean);
    if (paths.some((file) => /[\n\r\u2028\u2029]/.test(file))) throw new Error(`git ${args[0]}: a path under ${args.at(-1)} has a line break in its name`);
    return paths;
  };
  return { run, one, list };
}

function contentRange(repo, base, head) {
  if (!base || base === head) return null;
  const { run, one, list } = rangeGit(repo);
  // One git process per revision: `cat-file --batch` answers every file in order.
  const readAll = (rev, files) => {
    const r = spawnSync("git", ["cat-file", "--batch"], { cwd: repo, env: gitEnv(), input: files.map((f) => `${rev}:${f}`).join("\n") + "\n", maxBuffer: 256 * 1024 * 1024 });
    const bytes = r.stdout ?? Buffer.alloc(0); const out = new Map(); let at = 0;
    for (const f of files) {
      const nl = bytes.indexOf(0x0a, at); if (nl < 0) break;
      const header = bytes.subarray(at, nl).toString("utf8"); at = nl + 1;
      if (/ missing$/.test(header)) continue;
      const size = Number(header.split(" ")[2]);
      out.set(f, bytes.subarray(at, at + size).toString("utf8")); at += size + 1;
    }
    return out;
  };
  let published = {};
  try { published = JSON.parse(one(["show", `${head}:packages/release/rightkit-versions.json`]) ?? "{}").registry?.cargo ?? {}; } catch { published = {}; }
  return { run, one, list, head, base, readAll, published };
}

/** Committed push range: use its previous tip when appropriate, otherwise the merge base with origin/main. */
export function pushRange({ repo, commit, trunk = "origin/main", env = process.env, parentFallback = false }) {
  const { run, one } = rangeGit(repo);
  const head = one(["rev-parse", "--verify", `${commit}^{commit}`]);
  if (!head) return null;
  const named = String(env.RK_PUSH_BEFORE ?? "").trim();
  // The previous tip counts only when it is an ancestor of the head (not after a force push or on a pull request's synchronize).
  const ancestor = (rev) => run(["merge-base", "--is-ancestor", rev, head]).status === 0;
  // A branch is judged against where it leaves the trunk, never against its own previous tip: after it merges the
  // trunk in, before..head carries the trunk's own changes, which were judged when they landed (bogusyogi/orthic#36:
  // #2179's merge from main was refused for #2180's build.rs). A push to the trunk keeps before..head. Same rule as G28.
  const trunkTip = one(["rev-parse", "--verify", "--quiet", `${trunk}^{commit}`]);
  const onTrunk = !trunkTip || run(["merge-base", "--is-ancestor", head, trunkTip]).status === 0;
  const fromTrunk = trunkTip ? one(["merge-base", head, trunkTip]) : null;
  const base = (onTrunk && /^[0-9a-f]{40,64}$/.test(named) && !/^0+$/.test(named) && one(["rev-parse", "--verify", `${named}^{commit}`]) && ancestor(named) && named) || fromTrunk;
  // parentFallback: with neither a usable RK_PUSH_BEFORE nor the trunk (a packaged copy has no origin/main) the commit's first parent is the
  // base, as lint-waiver-added takes it; a commit with no parent returns `noBase` so the caller can refuse instead of comparing nothing.
  let from = base;
  if (!from && parentFallback && !trunkTip) {
    from = one(["rev-parse", "--verify", "--quiet", `${head}~1^{commit}`]);
    if (!from) {
      let feed = {};
      try { feed = JSON.parse(one(["show", `${head}:packages/release/rightkit-versions.json`]) ?? "{}").registry?.cargo ?? {}; } catch { feed = {}; }
      return { noBase: true, head, published: feed };
    }
  }
  return contentRange(repo, from, head);
}

function publishedManifestFrozen({ repo = REPO, commit = "HEAD", range = pushRange({ repo, commit, parentFallback: true }) }) {
  if (!range) return [];
  if (range.noBase) {
    if (!Object.keys(range.published).length) return [];
    return [{ subject: "published-manifest-frozen", problem: "no base to compare: neither RK_PUSH_BEFORE, origin/main nor a parent commit exists, so a published crate's manifest could not be compared", fix: "set RK_PUSH_BEFORE to the push's previous tip, or run it in a checkout that has origin/main or history" }];
  }
  const { list, head, base, readAll, published } = range;
  const changed = list(["diff", "--name-only", base, head, "--", "Cargo.toml", "crates/*/Cargo.toml"]);
  if (!changed.length) return [];
  const rootChanged = changed.includes("Cargo.toml");
  const dirsAt = (rev) => list(["ls-tree", "-d", "--full-tree", "--name-only", rev, "--", "crates/"]);
  const dirs = rootChanged ? dirsAt(head) : changed.filter((f) => f !== "Cargo.toml").map((f) => f.slice(0, -"/Cargo.toml".length));
  const files = ["Cargo.toml", ...dirs.map((d) => `${d}/Cargo.toml`)];
  const before = readAll(base, files); const after = readAll(head, files);
  const crates = (m) => new Map(dirs.filter((d) => m.has(`${d}/Cargo.toml`)).map((d) => [d, m.get(`${d}/Cargo.toml`)]));
  return frozenManifestProblems({ before: { root: before.get("Cargo.toml") ?? "", crates: crates(before) }, after: { root: after.get("Cargo.toml") ?? "", crates: crates(after) }, published })
    .map((p) => ({ subject: p.crate, problem: `${p.dir}/Cargo.toml: ${p.crate} ${p.version} is published, and this push changes its RightKit requirements at that version (${p.changed.join("; ")}); crates.io keeps ${p.version}'s old manifest, so consumers would lock the old requirements`, fix: `raise ${p.crate}'s version (a patch is enough) in the same push, and stage it in packages/release/rightkit-versions.json stagedCargo` }));
}

/** G34: a published crate's packaged contents are frozen at its version (scripts/ci/published-contents.mjs). Same push range as G29: a crate
 * folder with a changed file `cargo package` ships, at a version the feed records as published (registry.cargo), is refused. */
function publishedContentsFrozen({ repo = REPO, commit = "HEAD", range = pushRange({ repo, commit }) }) {
  if (!range) return [];
  const { list, run, head, base, readAll } = range;
  const changes = new Map();
  for (const f of list(["diff", "--no-renames", "--name-only", base, head, "--", "crates/"])) {
    const m = /^(crates\/[^/]+)\/(.+)$/.exec(f); if (!m) continue;
    if (!changes.has(m[1])) changes.set(m[1], []);
    changes.get(m[1]).push(m[2]);
  }
  if (!changes.size) return [];
  const FEED = "packages/release/rightkit-versions.json";
  const files = ["Cargo.toml", FEED, ...[...changes.keys()].map((d) => `${d}/Cargo.toml`)];
  const before = readAll(base, files); const after = readAll(head, files);
  const feed = (m) => { try { return JSON.parse(m.get(FEED) ?? "{}"); } catch { return {}; } };
  // Published at EITHER revision: a push that also edits the feed cannot unpublish the version it changes.
  const published = publishedVersions(feed(before), feed(after));
  // Pair by package name, so a crate whose folder moves in the same push is still compared with itself.
  const byName = new Map();
  for (const dir of changes.keys()) {
    for (const [side, m] of [["before", before], ["after", after]]) {
      const text = m.get(`${dir}/Cargo.toml`); if (text === undefined) continue;
      const name = packageIdentity(text, m.get("Cargo.toml") ?? "").name; if (!name) continue;
      if (!byName.has(name)) byName.set(name, {});
      Object.assign(byName.get(name), { [`${side}Dir`]: dir, [side]: text });
    }
  }
  const matched = [...byName.values()].filter((pair) => pair.before !== undefined && pair.after !== undefined);
  // The two committed trees answer every moved-crate diff. Keep modes as well as object IDs (mode-only changes
  // are part of git diff), and keep NUL-delimited names so spaces or non-ASCII do not become lost paths.
  const trees = new Map();
  const treeAt = (rev) => {
    if (trees.has(rev)) return trees.get(rev);
    const r = run(["ls-tree", "-rz", "--full-tree", rev, "--", "crates/"]);
    if (r.status !== 0) throw new Error(`git ls-tree failed for ${rev}`);
    const byDir = new Map();
    for (const line of r.stdout.split("\0").filter(Boolean)) {
      const tab = line.indexOf("\t");
      const m = /^(crates\/[^/]+)\/([\s\S]+)$/.exec(line.slice(tab + 1));
      if (!m) continue;
      if (!byDir.has(m[1])) byDir.set(m[1], new Map());
      byDir.get(m[1]).set(m[2], line.slice(0, tab));
    }
    trees.set(rev, byDir);
    return byDir;
  };
  const pairs = matched.map((pair) => {
    if (pair.beforeDir === pair.afterDir) return { ...pair, files: changes.get(pair.afterDir) };
    const was = treeAt(base).get(pair.beforeDir); const now = treeAt(head).get(pair.afterDir);
    if (!was || !now) throw new Error(`missing committed tree for moved crate ${pair.beforeDir} -> ${pair.afterDir}`);
    const files = [...new Set([...was.keys(), ...now.keys()])].filter((rel) => was.get(rel) !== now.get(rel));
    return { ...pair, files };
  });
  // Test-only changes need no version: judge changed Rust files and Cargo.toml without test code, and read their possible
  // module declarations. A Rust file under tests/ needs a scan of src and build.rs: reuse the committed trees when already read.
  const sourced = pairs.some((pair) => pair.files.some(isOwnTestFile));
  if (sourced) {
    for (const rev of [base, head]) {
      for (const [dir, files] of treeAt(rev)) {
        if (/[\n\r\u2028\u2029]/.test(dir) || [...files.keys()].some((rel) => /[\n\r\u2028\u2029]/.test(rel))) {
          throw new Error("git ls-tree: a path under crates/ has a line break in its name");
        }
      }
    }
  }
  const sourcesAt = (rev, dir) => [...(treeAt(rev).get(dir)?.keys() ?? [])]
    .filter((f) => f === "build.rs" || (f.startsWith("src/") && f.endsWith(".rs"))).map((f) => `${dir}/${f}`);
  const plans = pairs.map((pair) => {
    const wanted = new Set();
    for (const rel of pair.files) {
      if (rel !== "Cargo.toml" && !rel.endsWith(".rs")) continue;
      wanted.add(rel);
      for (const parent of moduleParents(rel)?.parents ?? []) wanted.add(parent);
    }
    const own = pair.files.some(isOwnTestFile);
    return { pair, wanted, sources: own ? { before: sourcesAt(base, pair.beforeDir).map((path) => `${base}:${path}`), after: sourcesAt(head, pair.afterDir).map((path) => `${head}:${path}`) } : null };
  });
  const objects = readObjects(repo, plans.flatMap(({ pair, wanted, sources }) => [
    ...[...wanted].flatMap((rel) => [`${base}:${pair.beforeDir}/${rel}`, `${head}:${pair.afterDir}/${rel}`]),
    ...(sources ? [...sources.before, ...sources.after] : []),
  ]));
  const textOf = (spec) => objects.get(spec)?.bytes.toString("utf8");
  for (const { pair, wanted, sources } of plans) {
    const rev = { before: base, after: head };
    pair.read = (side, rel) => (wanted.has(rel) ? textOf(`${rev[side]}:${pair[`${side}Dir`]}/${rel}`) : undefined);
    if (sources) {
      const held = { before: sources.before.map(textOf).filter((text) => text !== undefined), after: sources.after.map(textOf).filter((text) => text !== undefined) };
      pair.sources = (side) => held[side];
    }
  }
  return frozenContentProblems({ pairs, beforeRoot: before.get("Cargo.toml") ?? "", afterRoot: after.get("Cargo.toml") ?? "", published })
    .map((p) => p.kind === "contents"
      ? { subject: p.crate, problem: `${p.dir}: ${p.crate} ${p.version} is published, and this push changes files its package ships at that version (${p.files.slice(0, 5).join(", ")}${p.files.length > 5 ? `, and ${p.files.length - 5} more` : ""}); crates.io keeps ${p.version}'s files, so package verify and every consumer build the old ones`, fix: `raise ${p.crate}'s version (a patch is enough) in the same push, with its CHANGELOG entry, and stage it in packages/release/rightkit-versions.json stagedCargo; or keep the change out of the package (a test outside its include list)` }
      : p.kind === "lowered"
        ? { subject: p.crate, problem: `${p.dir}: ${p.crate}'s version goes down, ${p.was} -> ${p.version}; a crate's version only rises`, fix: `keep ${p.was} or raise it` }
        : { subject: p.crate, problem: `${p.dir}: ${p.crate}'s version moves ${p.was} -> ${p.version}, a version already published; main would then hold this push's files under the number crates.io keeps for other files`, fix: `keep ${p.was} (or raise it); a published version is never reused` });
}

// G32: no crate an app ships reads a release-switch selector in non-test source (scripts/ci/release-switch-reads.mjs). Gate 0.6.97 Tier 1
// t8 refused pulse-hub.exe at package for rightkit-control's RIGHTKIT_QA_HIDDEN read (bogusyogi/rightkit#2003); only the built binary showed it.
function releaseSwitchReads({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const registry = readJson(root, "packages/release/release-switch-registry.json");
  return releaseSwitchReadProblems({ files, read: (file) => readText(root, file) ?? "", registry })
    .map((p) => ({ subject: p.subject, problem: p.problem, fix: "take the option from the owner session or the per-run launch file, never from a deny-listed environment name; QA-only code goes behind #[cfg(test)] or into rightkit-qa" }));
}

// G35: a build script reads and watches only its own crate (scripts/ci/build-script-scope.mjs). rightkit-context-runtime 0.1.7 ran git
// and watched RightKit's HEAD, so every commit rebuilt it; only the R2.2 step 4 leaf check showed it, after a 3 h 47 min cold build (#2184).
function buildScriptScope({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return buildScriptScopeProblems({ files, read: (file) => readText(root, file) ?? "", sha256, exceptions: readJson(root, "ci/build-script-scope.json") ?? {} });
}

// G36: every check after Class A is mapped to the Class A ids that find its failures first (scripts/ci/class-a-coverage.mjs).
function classACoverage({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return classACoverageProblems({ scansText: readText(root, "packages/release/deterministic-scans.mjs") ?? "", coverage: readJson(root, "ci/class-a-coverage.json") ?? {}, ruleIds: RULES.map((rule) => rule.id) });
}

// G39: a changelog that says Breaking under a number that says compatible (scripts/ci/breaking-version.mjs). The registry record is the
// last published version; the tree's version and changelog are this commit's.
function breakingVersion({ root }) {
  const feed = readJson(root, "packages/release/rightkit-versions.json");
  if (!feed) return [];
  const unit = (name, version, dir) => ({ name, version, file: `${dir}/CHANGELOG.md`, changelog: readText(root, `${dir}/CHANGELOG.md`) });
  const units = [
    ...[...workspaceCrates(root)].map(([name, crate]) => unit(name, crate.version, crate.dir)),
    ...[...workspacePackages(root)].map(([name, pkg]) => unit(name, pkg.manifest.version, pkg.dir)),
  ];
  return breakingVersionProblems({ units, published: { ...feed.registry?.cargo, ...feed.registry?.npm } });
}

const MANDATORY_SET = "packages/release/ownership-mandatory-set.json";

/** The mandatory set's header says registryMax records the version its `min` floor was taken from, and that both are raised
 * together. A file with no such entry is refused too, so a renamed key cannot pass unread. */
function mandatoryFloors({ root, files }) {
  if (!files.includes(MANDATORY_SET)) return [];
  const out = [];
  let seen = 0;
  const walk = (value) => {
    if (value === null || typeof value !== "object") return;
    if (Object.hasOwn(value, "registryMax")) {
      seen++;
      if (value.min !== value.registryMax) out.push({ file: MANDATORY_SET, subject: value.name, problem: `${MANDATORY_SET}: ${value.name} has min ${value.min} and registryMax ${value.registryMax}`, fix: "set both to the same version: the floor and the version it was taken from are raised together" });
    }
    Object.values(value).forEach(walk);
  };
  walk(readJson(root, MANDATORY_SET));
  if (!seen) out.push({ file: MANDATORY_SET, subject: "registryMax", problem: `${MANDATORY_SET} is not valid JSON or has no registryMax entry, so its floors cannot be checked`, fix: "restore the file, or change this rule with the shape" });
  return out;
}

const appRule = (id) => APP_RULES.find((rule) => rule.id === id) ?? (() => { throw new Error(`packages/release/app-check.mjs has no rule ${id}`); })();
const APP_RULES_FIRST = ["eol-policy", "file-url", "retired-alias"];

/** G37: a push that touches the workflows or the CI scripts runs the publish route's own contract (scripts/ci/publish-preflight.mjs),
 * the checks CI's publish-route job and publish.yml's plan job run. Read-only and seconds long; before this a change could pass
 * preflight and Class A and fail only in CI (rightkit#2206's first run; orthic#36 proposal 75). */
export const PUBLISH_ROUTE_PATHS = Object.freeze([".github/workflows/", "scripts/ci/"]);
const PUBLISH_UPLOADER = /upload\.mjs|owner-upload|upload-gate-package|publish\.mjs|npm publish|cargo publish|publish-swift/;
export function publishRouteContract({ root, repo = REPO, commit = "HEAD", range = pushRange({ repo, commit }), checks = PUBLISH_ROUTE_CHECKS, spawn = spawnSync }) {
  if (!range) return [];
  const changed = (range.one(["diff", "--name-only", range.base, range.head]) ?? "").split("\n").filter(Boolean);
  const validateContract = changed.some((f) => f === "docs/GATE-CONTRACT.md" || f === "packages/release/contract-nn.json");
  const validateRoute = changed.some((f) => PUBLISH_ROUTE_PATHS.some((p) => f.startsWith(p)));
  if (!validateRoute && !validateContract) return [];
  // The contract scripts are RightKit's own; an app repository's workflow change has no publish route here (legion's GC-T26 bump, #2239).
  if (!fs.existsSync(path.join(root, RIGHTKIT_TREE))) return [];
  const out = [];
  // GC-T25 applies even to new workflows. A change to the shared CI workflow
  // also needs exact planner coverage because it is a global input (#2351).
  const workflow = ".github/workflows/ci.yml";
  for (const name of changed.filter((f) => /^\.github\/workflows\/[^/]+\.ya?ml$/.test(f))) {
    const file = path.join(root, name);
    const required = name === workflow || name === ".github/workflows/chrome-pins.yml";
    if (!required && !fs.existsSync(file)) continue;
    try {
      const bytes = fs.readFileSync(file);
      const on = parseYaml(bytes.toString("utf8")).on ?? {};
      const triggers = typeof on === "string" ? [on] : Array.isArray(on) ? on : Object.keys(on);
      if (required && (triggers.length !== 1 || triggers[0] !== "workflow_dispatch")) throw new Error("expected workflow_dispatch alone");
      const automatic = triggers.find((key) => ["push", "pull_request", "pull_request_target"].includes(key));
      if (automatic) throw new Error(`automatic ${automatic} trigger`);
      if (/^\.github\/workflows\/publish[^/]*\.ya?ml$/.test(name) && triggers.includes("schedule") && PUBLISH_UPLOADER.test(bytes.toString("utf8"))) {
        throw new Error("schedule trigger on a workflow that runs an uploader (a scheduled run would publish untested bytes)");
      }
    } catch (error) {
      out.push({ problem: `${name} violates GC-T25 (C1): ${error.message}`,
        fix: "keep CI dispatch-only and qualify any replacement workflow with its plan coverage" });
    }
  }
  const selected = validateRoute ? [...checks] : [];
  // Check AA20 in the same exported tree as the publish contract. The CI
  // suite covers it again as part of the full release package tests.
  if (validateRoute && checks.length) selected.push(["node", ["--test", "packages/release/acceptance-callers.test.mjs"]]);
  // Reuse the release suite's own requirement-index and contract digest assertions before dispatch.
  if (validateContract) selected.push(["node", ["--test", "packages/release/gate-contract-links.test.mjs", "packages/release/app-acceptance-admission.test.mjs"]]);
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT; // Node silently skips a nested --test invocation.
  for (const [command, args] of selected) {
    const r = spawn(command === "node" ? process.execPath : command, args, { cwd: root, env, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    if (r.status === 0) continue;
    const text = `${r.stdout ?? ""}${r.stderr ?? ""}`.trim().split("\n").slice(-12).join("\n");
    out.push({ problem: `the publish route's contract fails: ${command} ${args.join(" ")} (exit ${r.status ?? r.error?.code}): ${text}`, fix: "fix the workflow or script so `node scripts/ci/publish-preflight.mjs` passes, then commit" });
  }
  return out;
}

const CRATE_REGISTRY_COPY = "crates/rightkit-ownership/src/ownership-repositories.json";
// The crate embeds its own copy of the catalog, which syncConsumerCopies does not write; only the crate's test compared
// it, so a stale copy stopped the publication and not the push (rightkit-ownership 0.4.8).
const CRATE_CATALOG_COPY = "crates/rightkit-ownership/catalog/ownership-catalog.json";
const CATALOG_SOURCE = "packages/release/rightkit-ownership.json";

/** G38: the byte copies packages/release keeps under packages/build-control-policy/src (rightkit-sync.mjs syncConsumerCopies: the
 * ownership catalog, fingerprints, repository registry, version feed and their helpers) equal their sources. They fell about 1,000
 * lines behind the catalog regenerated in dd6659e20 and lost the playright repository row, and nothing noticed (rightkit#2122;
 * orthic#36 proposal 107). The list of copies is syncConsumerCopies' own: it runs against a scratch copy of the two folders, and
 * any file it would rewrite is stale. */
export function consumerCopies({ root, files, sync = syncConsumerCopies }) {
  const triggers = ["packages/release/rightkit-sync.mjs", "packages/release/ownership-repositories.json", CRATE_REGISTRY_COPY, CRATE_CATALOG_COPY, CATALOG_SOURCE];
  if (!files.some((file) => triggers.includes(file))) return [];
  const scratch = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-consumer-copies-"));
  try {
    const release = path.join(root, "packages", "release");
    fs.mkdirSync(path.join(scratch, "packages", "release"), { recursive: true });
    for (const entry of fs.readdirSync(release, { withFileTypes: true })) {
      if (entry.isFile()) fs.copyFileSync(path.join(release, entry.name), path.join(scratch, "packages", "release", entry.name));
    }
    const policy = path.join(root, "packages", "build-control-policy", "src");
    fs.mkdirSync(path.join(scratch, "packages", "build-control-policy"), { recursive: true });
    if (fs.existsSync(policy)) fs.cpSync(policy, path.join(scratch, "packages", "build-control-policy", "src"), { recursive: true });
    const crateSrc = path.join(root, "crates", "rightkit-ownership", "src");
    fs.mkdirSync(path.join(scratch, "crates", "rightkit-ownership", "src"), { recursive: true });
    const crateCopy = path.join(crateSrc, "ownership-repositories.json");
    if (fs.existsSync(crateCopy)) fs.copyFileSync(crateCopy, path.join(scratch, "crates", "rightkit-ownership", "src", "ownership-repositories.json"));
    const embedded = path.join(root, CRATE_CATALOG_COPY);
    const stale = fs.existsSync(embedded) && !fs.readFileSync(embedded).equals(fs.readFileSync(path.join(root, CATALOG_SOURCE)))
      ? [{ subject: CRATE_CATALOG_COPY, problem: `${CRATE_CATALOG_COPY} is not a byte copy of ${CATALOG_SOURCE}`, fix: `copy ${CATALOG_SOURCE} over ${CRATE_CATALOG_COPY}` }]
      : [];
    return [...stale, ...sync(scratch).map((file) => ({ subject: file, problem: `${file} is not a byte copy of its source in packages/release`, fix: "node packages/release/cli/right-release.mjs ownership --write-manifest (or node packages/release/rightkit-sync.mjs for the version feed alone), then commit the copies; never edit a copy by hand" }))];
  } catch (error) {
    return [{ problem: `the consumer copies could not be compared: ${error.message}`, fix: "packages/release must hold every source syncConsumerCopies names" }];
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}

/** G38: the catalog holds what the units declare. Only a release-package test compared them, so a batch that added
 * packages/relay-worker reached main with a stale catalog and stopped the publication. */
export function catalogCurrent({ root, files }) {
  if (!files.some((file) => file === CATALOG_SOURCE || /^(crates|packages|swift)\/[^/]+\/(rightkit-ownership|ownership-declaration)\.json$/.test(file))) return [];
  const fix = "node packages/release/cli/right-release.mjs ownership --write-manifest (--approve-new-capabilities for a new unit), then commit every copy";
  try {
    return `${JSON.stringify(generateOwnershipCatalog(root), null, 2)}\n` === readText(root, CATALOG_SOURCE)
      ? [] : [{ subject: CATALOG_SOURCE, problem: `${CATALOG_SOURCE} differs from the units' ownership declarations`, fix }];
  } catch (error) {
    rethrowIfTomlLoadError(error);
    return [{ subject: CATALOG_SOURCE, problem: `the ownership catalog could not be generated: ${error.message}`, fix }];
  }
}

/** G42: every committed JavaScript test is started by a gate step, and every npm package that can be published has a gate workspace. */
function nodeTestsRun({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const gate = loadTomlParse()(readText(root, ".gate.toml") ?? "");
  return [...unrunNodeTests({ files, gate, read: (file) => readText(root, file) ?? "", readJson: (file) => readJson(root, file) }), ...ungatedPackages({ packages: workspacePackages(root), gate })];
}

/** G43: packages/release only gets smaller (scripts/ci/release-size.mjs), judged against where the branch left main. */
export function releaseSize({ root, files, repo = REPO, commit = "HEAD", commands = Object.keys(COMMAND_TABLE), before }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const limitAt = (rev) => { try { return JSON.parse(rangeGit(repo).one(["show", `${rev}:${SIZE_FILE}`])); } catch { return null; } };
  const base = before === undefined ? pushRange({ repo, commit, parentFallback: true })?.base : null;
  return releaseSizeProblems({ files, size: (file) => fs.statSync(path.join(root, file)).size, commands, limit: readJson(root, SIZE_FILE), before: before === undefined ? base && limitAt(base) : before });
}

export const RULES = Object.freeze([
  appRule("eol-policy"),
  { id: "eol-pinned", gap: "G25", run: eolPinned },
  { id: "consumer-recipe", gap: "G01", run: consumerRecipes },
  { id: "npm-recipe", gap: "G01", run: npmRecipes },
  { id: "npm-surface", gap: "G02", run: npmSurface },
  { id: "npm-surface-self-check", gap: "G02", run: () => g02SelfCheck() },
  { id: "version-pins", gap: "G03", run: versionPins },
  { id: "feed-legacy", gap: "G27", run: feedLegacy },
  { id: "published-manifest-frozen", gap: "G29", run: publishedManifestFrozen },
  { id: "published-contents-frozen", gap: "G34", run: publishedContentsFrozen },
  { id: "consumer-locks", gap: "G08", run: consumerLocks },
  appRule("file-url"),
  { id: "generated-docs", gap: "G10", run: generatedDocs },
  { id: "shared-behavior-presentation", gap: "G40", run: sharedBehaviorPresentation },
  { id: "tmpdir-realpath", gap: "G26", run: tmpdirRealpath },
  { id: "gate-table-twice", gap: "G41", run: gateTableTwice },
  { id: "release-switch-reads", gap: "G32", run: releaseSwitchReads },
  { id: "build-script-scope", gap: "G35", run: buildScriptScope },
  { id: "class-a-coverage", gap: "G36", run: classACoverage },
  { id: "publish-route-contract", gap: "G37", run: (o) => publishRouteContract(o) },
  { id: "consumer-copies", gap: "G38", run: (o) => [...consumerCopies(o), ...catalogCurrent(o)] },
  { id: "breaking-version", gap: "G39", run: breakingVersion },
  { id: "mandatory-floors", gap: "P9", run: mandatoryFloors },
  { id: "node-tests-run", gap: "G42", run: nodeTestsRun },
  { id: "release-size", gap: "G43", run: (o) => releaseSize(o) },
  appRule("retired-alias"),
  // G13-G22, the app defects, in app-check's order.
  ...APP_RULES.filter((rule) => !APP_RULES_FIRST.includes(rule.id)),
]);

/** Run the selected rules over an exported tree. Returns { failures: [{ rule, gap, problem, fix, ... }], timings }. */
export function runRules({ repo = REPO, ...options }) {
  return runAppRules({ repo, rules: RULES, ...options });
}

/**
 * The folders of the workspaces a build named (OD-31), or null for the whole repository: no name given, or a workspace at the root named.
 * A name with a [workspace.x] entry is its dir (crates/<name> without one). A name without an entry is a unit Gate discovered:
 * crates/<name> or packages/<name> whose manifest carries that name (`manifestName(file)` reads it). A name that is neither is an
 * error, never "everything": a typo must not turn a named build into a whole-repository one, nor the reverse.
 */
export function namedFolders(names, gateToml, manifestName = () => null) {
  const ids = String(names ?? "").split(/\s+/).filter(Boolean);
  if (!ids.length) return null;
  const folders = [];
  let root = false;
  for (const id of ids) {
    const body = gateToml.split(`[workspace.${id}]\n`)[1]?.split(/^\[/m)[0];
    let dir = body === undefined ? null : /^dir\s*=\s*"([^"]*)"/m.exec(body)?.[1] ?? `crates/${id}`;
    if (dir === null) {
      dir = [[`crates/${id}`, "Cargo.toml"], [`packages/${id}`, "package.json"]].find(([folder, file]) => [id, `@rightkit/${id}`].includes(manifestName(`${folder}/${file}`)))?.[0] ?? null;
      if (dir === null) throw new Error(`build named ${id}, which is neither a [workspace.${id}] of .gate.toml nor crates/${id} or packages/${id} with that name`);
    }
    if (dir === "." || dir === "") root = true;
    else folders.push(dir.replace(/\/+$/, ""));
  }
  return root ? null : folders;
}

/** True when a failure names packages or crates and none of them is in a named folder: it stops that unit's publish, not this build. */
export function ofAnotherUnit(failure, folders) {
  const text = `${failure.file ?? ""} ${failure.problem ?? ""}`;
  const units = new Set();
  for (const m of text.matchAll(/@rightkit\/([a-z0-9][a-z0-9-]*)/g)) units.add(`packages/${m[1]}`);
  for (const m of text.matchAll(/\b(packages|crates)\/([A-Za-z0-9][\w.-]*)/g)) units.add(`${m[1]}/${m[2]}`);
  for (const m of text.matchAll(/\bci\/consumers\/npm\/([a-z0-9][a-z0-9-]*)/g)) units.add(`packages/${m[1]}`);
  if (!units.size) return false;
  return ![...units].some((unit) => folders.some((folder) => unit === folder || unit.startsWith(`${folder}/`) || folder.startsWith(`${unit}/`)));
}

// What a rule is about, for a build that names its workspaces (OD-31). A rule listed in RULE_UNITS reads only the records of units under
// those roots, so a build that names none of them does not run it. A rule in FILE_SCANNERS judges each file it is handed on its own, so
// such a build hands it the named folders and the files of no unit. A rule in neither list always runs with every file: nothing is left
// out by silence. Push, CI and publish name nothing and run every rule over every file.
export const RULE_UNITS = Object.freeze({ "consumer-recipe": ["crates"], "npm-recipe": ["packages"], "npm-surface": ["packages"] });
export const FILE_SCANNERS = Object.freeze(new Set(["retired-alias", "file-url", "suite-updater-key", "engine-record-store", "suite-key-literal", "qa-platform", "scenario-skip", "ffmpeg-release-escape", "doc-comment-bare-cr"]));
// A rule here judges every unit from the repository's records, so it cannot be narrowed to folders. A build that names its workspaces runs
// it only when the commit changed a file in a named folder or under one of the rule's own inputs; otherwise nothing it reads for this build
// moved. Without a list of changed files it runs. Push, CI and publish name nothing and always run it.
export const RULE_INPUTS = Object.freeze({ "version-pins": ["ci", "packages/release"], "consumer-recipe": ["ci", "packages/release"] });
const within = (folder, root) => folder === root || folder.startsWith(`${root}/`);
const unitOf = (file) => /^(?:crates|packages)\/[^/]+(?=\/)/.exec(file)?.[0] ?? null;

/** The rules a build that named `folders` runs, and the ids it skips. No folders: every rule, as given. */
export function rulesFor(rules, folders, changed = null) {
  if (!folders) return { rules, skipped: [], narrowed: [] };
  const untouched = (rule) => changed !== null && RULE_INPUTS[rule.id] && !changed.some((file) => [...folders, ...RULE_INPUTS[rule.id]].some((root) => within(file, root)));
  const skipped = rules.filter((rule) => untouched(rule) || (RULE_UNITS[rule.id] && !folders.some((folder) => RULE_UNITS[rule.id].some((root) => within(folder, root))))).map((rule) => rule.id);
  const mine = (file) => { const unit = unitOf(file); return unit === null || folders.some((folder) => within(unit, folder) || within(folder, unit)); };
  const narrowed = rules.filter((rule) => FILE_SCANNERS.has(rule.id)).map((rule) => rule.id);
  return {
    skipped, narrowed,
    rules: rules.filter((rule) => !skipped.includes(rule.id)).map((rule) => (FILE_SCANNERS.has(rule.id)
      ? { ...rule, run: (input, ...rest) => rule.run({ ...input, files: (input.files ?? []).filter(mine) }, ...rest) } : rule)),
  };
}

// Local Gate checks the current source. Keep artifact/version and workflow guards
// using its explicit content range, but do not treat a local build as a push.
const SOURCE_RANGE_RULES = new Set(["published-manifest-frozen", "published-contents-frozen", "publish-route-contract"]);
const COMMITTED_HISTORY_RULES = new Set(["commit-citations"]);
export function sourceRulesFor(base, rules = RULES) {
  return rules.filter((rule) => !COMMITTED_HISTORY_RULES.has(rule.id)).map((rule) => SOURCE_RANGE_RULES.has(rule.id)
    ? { ...rule, run: (input) => rule.run({ ...input, range: contentRange(input.repo, base, input.commit) }) }
    : rule.id === "lint-waiver-added" ? { ...rule, run: (input) => rule.run({ ...input, sourceBase: base }) }
      : rule);
}

export function main(argv, io = {}) {
  // RightKit checks itself with every rule: the compile/release tiers (app-check.mjs TIERS) exist for the apps, not for the owner.
  const args = argv.includes("--rule-tier") ? argv : [...argv, "--rule-tier", "release"];
  const { folders = null, changed = null, sourceBase = null, ...rest } = io;
  const options = { defaultRepo: REPO, rules: RULES, label: "preflight", central: REPO, ...rest };
  if (sourceBase) options.rules = sourceRulesFor(sourceBase, options.rules);
  // A build that names its workspaces is stopped only by what is about them or about no unit at all (OD-31). Publish and push name none.
  let elsewhere = 0;
  if (folders) {
    const selected = rulesFor(options.rules, folders, changed);
    console.log(`preflight: named build: ${selected.skipped.length} rule(s) not run (${selected.skipped.join(", ") || "none"}); ${selected.narrowed.length} read only the named folders and files of no unit (${selected.narrowed.join(", ") || "none"})`);
    options.rules = selected.rules.map((rule) => ({ ...rule, run: (...values) => rule.run(...values).filter((f) => !(ofAnotherUnit(f, folders) && ++elsewhere)) }));
    process.on("exit", () => { if (elsewhere) console.log(`preflight: ${elsewhere} problem(s) in units this build did not name were left out (${folders.join(", ")} named); they still stop those units' publish. main would be red: run \`node scripts/preflight.mjs\` (every rule, no names) before a merge`); });
  }
  // The gate has just passed the compile-tier rules on this exact commit (it names it in RK_PREFLIGHT_COMPILE_TIER_PASSED); running them again
  // here was repeated work (GC-A27 NN01; 95 s twice on RightKit, rightkit#2053). Only a match on the commit this preflight checks skips them.
  const at = args.indexOf("--commit");
  const passed = process.env.RK_PREFLIGHT_COMPILE_TIER_PASSED;
  if (passed && at >= 0 && args[at + 1] === passed) options.rules = options.rules.filter((rule) => !COMPILE_TIER_IDS.has(rule.id));
  const diagnosticDir = process.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR;
  if (!diagnosticDir) return appCheckMain(args, options);
  const timings = [];
  const known = new Set(RULES.map((rule) => rule.id));
  options.rules = options.rules.map((rule) => ({ ...rule, run: (...values) => {
    const started = performance.now();
    try { return rule.run(...values); }
    finally { try { if (known.has(rule.id)) timings.push({ label: rule.id, ms: performance.now() - started, count: 1 }); } catch {} }
  } }));
  return appCheckMain(args, options).finally(() => writePerformanceDiagnostic(diagnosticDir, 'preflight', timings));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(await main(process.argv.slice(2)));
}

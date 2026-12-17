// A release plan keeps work that cannot run in a standalone gate list. In
// particular an E2E crate is linked by Cargo, then the app it tests is
// qualified through installed QA. The plan is never a receipt for that work.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { loadTomlParse } from "../toml-parser.mjs";
import { plan, renderPlannedSteps } from "./scan-steps.mjs";

const platforms = { linux: "linux", darwin: "darwin", win32: "win32", macos: "darwin", windows: "win32" };
const sha256 = (text) => createHash("sha256").update(text).digest("hex");
const git = (root, ...args) => execFileSync("git", args, { cwd: root, encoding: "utf8", windowsHide: true, maxBuffer: 32 << 20 });
function refuse(reason) { throw new Error("right-release steps: " + reason); }

const canonicalPath = (p) => {
  const resolved = fs.realpathSync.native(p);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
};

function identity(root) {
  const top = git(root, "rev-parse", "--show-toplevel").trim();
  if (canonicalPath(top) !== canonicalPath(root)) refuse("select the repository root");
  if (git(root, "status", "--porcelain", "--untracked-files=all")) refuse("qualification planning requires a clean checkout");
  const [commit, tree] = git(root, "rev-parse", "HEAD", "HEAD^{tree}").trim().split(/\r?\n/);
  return { commit, tree };
}

// Never evaluate an app's JavaScript or a command supplied by the plan.
function installedStage(row, scans, tracked, read) {
  const compile = scans.filter((s) => s.id === row.id);
  if (row.kind !== "e2e-crate" || compile.length !== 1 || !compile[0].e2e ||
      compile[0].tool !== "cargo" || compile[0].args[0] !== "test" ||
      !compile[0].args.includes("--no-run")) refuse("no unique compile-only binding for " + row.id);
  let dir = row.dir;
  for (;;) {
    if (tracked.has(path.posix.join(dir, "right-release.config.json"))) break;
    if (dir === "." || path.posix.dirname(dir) === dir) refuse("missing tracked release config for " + row.id);
    dir = path.posix.dirname(dir);
  }
  const config = path.posix.join(dir, "right-release.config.json");
  const release = JSON.parse(read(config));
  const journeys = release.qa?.journeys;
  if (!journeys || typeof journeys !== "object" || Array.isArray(journeys)) refuse("missing qa.journeys for " + row.id);
  const rel = journeys.manifest ?? "journeys.toml";
  if (typeof rel !== "string" || /[\\:]/.test(rel) || rel.startsWith("/") || rel.split("/").includes("..")) refuse("invalid journeys path for " + row.id);
  const manifest = path.posix.join(dir, rel);
  if (!tracked.has(manifest)) refuse("missing tracked journeys manifest for " + row.id);
  const text = read(manifest);
  const spec = loadTomlParse()(text);
  if (!release.app || spec.app !== release.app) refuse("wrong app in journeys manifest for " + row.id);
  const targets = {};
  for (const [platform, os] of [["mac", "macos"], ["win", "windows"]]) {
    const required = (spec.journey ?? []).filter((j) => j.release_critical === true && Array.isArray(j.platforms) && j.platforms.includes(os)).map((j) => j.id);
    if (!required.length || new Set(required).size !== required.length || required.some((id) => typeof id !== "string" || !id.trim())) {
      refuse("invalid or empty required journeys for " + row.id + " on " + os);
    }
    targets[platform] = { journeys: required.sort(), argv: ["right-release", "qa", "--stage", "installed", "--platform", platform, "--config", config], requires: ["--release", "--qualification-plan"] };
  }
  return { id: row.id, kind: "installed-qa", crate: row.crate, app: release.app, config, manifest, manifestSha256: sha256(text), targets };
}

// The package is the sealed input consumed by each installed suite for
// this config. Group all suites for an app, so publication cannot drop one
// when two different QA crates consume the same package.
function releaseOrder(stages) {
  const apps = new Map();
  for (const { app, config, id } of stages) {
    if (!apps.has(config)) apps.set(config, { app, config, prerequisites: { package: [], publication: ["package"] } });
    const { prerequisites } = apps.get(config);
    prerequisites[id] = ["package"];
    prerequisites.publication.push(id);
  }
  return [...apps.values()];
}

function checkReleaseOrder(supplied, expected) {
  if (!Array.isArray(supplied) || supplied.length !== expected.length) refuse("missing or extra release dependency graph");
  for (const [i, { config, prerequisites: required }] of expected.entries()) {
    const edges = supplied[i]?.prerequisites;
    if (supplied[i]?.config !== config || !edges || typeof edges !== "object" || Array.isArray(edges) ||
        !isDeepStrictEqual(Object.keys(edges).sort(), Object.keys(required).sort())) {
      refuse("release dependency nodes differ for " + config);
    }
    const done = new Set();
    const active = new Set();
    function visit(id) {
      if (done.has(id)) return;
      if (active.has(id)) refuse("release dependency cycle in " + config + ": " + [...active, id].join(" -> "));
      const deps = edges[id];
      if (!Array.isArray(deps) || deps.some((dep) => typeof dep !== "string" || !Object.hasOwn(edges, dep))) {
        refuse("unknown release prerequisite for " + config + ": " + id);
      }
      active.add(id);
      deps.forEach(visit);
      active.delete(id);
      done.add(id);
    }
    Object.keys(required).forEach(visit);
    for (const [id, deps] of Object.entries(required)) {
      for (const dep of deps) {
        if (!edges[id].includes(dep)) refuse("missing release prerequisite in " + config + ": " + id + " requires " + dep);
      }
    }
  }
}

export function generateQualificationPlan(root, host, { runner, fingerprints } = {}) {
  if (!Object.hasOwn(platforms, host)) refuse("supply --host linux, darwin or win32");
  const platform = platforms[host];
  const source = identity(root);
  const planned = plan(root, { platform, includeTests: true, quietTests: "local" });
  const trustedPreflight = [];
  const scans = planned.scans.filter((row) => {
    if (!row.deferred || row.advise) return true;
    // Only this check has an explicit separate-checkout execution contract.
    // The caller must supply a trusted checker, never the inspected copy.
    if (row.id !== "generated-docs" || row.class !== "A" || !row.deferred.includes("trusted-root")) {
      refuse("required row " + row.id + " cannot be generated: " + row.deferred);
    }
    trustedPreflight.push({ id: row.id, cwd: "trusted-root", argv: [row.tool, ...row.args] });
    return false;
  });
  const tracked = new Set(git(root, "ls-files", "-z").split("\0").filter(Boolean));
  const read = (file) => git(root, "show", source.commit + ":" + file);
  const stages = planned.qualifyOwed.map((row) => installedStage(row, scans, tracked, read));
  if (new Set(stages.map((stage) => stage.id)).size !== stages.length) refuse("duplicate qualification stages");
  const { list } = renderPlannedSteps(root, { ...planned, scans }, { host: platform, runner, fingerprints });
  if (!isDeepStrictEqual(source, identity(root))) refuse("source changed during planning");
  return { schema: "rightkit.qualification-plan/1", source, platform, trustedPreflight, gate: list, stages, releaseOrder: releaseOrder(stages) };
}

export function verifyQualificationPlan(root, host, file) {
  const serialized = fs.readFileSync(file, "utf8");
  const supplied = JSON.parse(serialized);
  const expected = generateQualificationPlan(root, host);
  if (!Array.isArray(supplied?.stages)) refuse("missing qualification stages");
  const ids = new Set();
  for (const stage of supplied.stages) {
    if (!stage?.id || ids.has(stage.id)) refuse("empty or duplicate qualification stage " + stage?.id);
    ids.add(stage.id);
  }
  for (const stage of expected.stages) {
    if (!ids.has(stage.id)) refuse("missing required qualification stage " + stage.id);
  }
  checkReleaseOrder(supplied?.releaseOrder, expected.releaseOrder);
  if (!isDeepStrictEqual(supplied, expected)) refuse("plan differs from the selected source, host or required work");
  return { plan: expected, sha256: sha256(serialized) };
}

export function qualificationCommand(args, cwd) {
  const flags = new Map();
  for (let i = 0; i < args.length; i++) {
    const key = args[i];
    if (!["--qualification-plan", "--root", "--host", "--verify"].includes(key) || flags.has(key)) refuse("unknown or repeated option " + key);
    const value = key === "--qualification-plan" ? true : args[++i];
    if (!value || String(value).startsWith("--")) refuse("missing argument for " + key);
    flags.set(key, value);
  }
  if (!flags.has("--qualification-plan")) refuse("--verify requires --qualification-plan");
  const root = path.resolve(cwd, flags.get("--root") ?? ".");
  const host = flags.get("--host");
  if (!flags.has("--verify")) return generateQualificationPlan(root, host);
  const { plan: checked, sha256: digest } = verifyQualificationPlan(root, host, path.resolve(cwd, flags.get("--verify")));
  return { verified: true, sha256: digest, source: checked.source, platform: checked.platform, stages: checked.stages.map((s) => s.id) };
}

// Called by the actual QA command before installation, key access or receipt
// creation. A complete plan for an unrelated app or host cannot authorize it.
export function checkQaPlan(file, configPath, platform) {
  const root = git(path.dirname(configPath), "rev-parse", "--show-toplevel").trim();
  const { plan: checked } = verifyQualificationPlan(root, process.platform, file);
  if (({ win: "win32", mac: "darwin" })[platform] !== process.platform) refuse("installed QA requires its native host");
  if (!checked.stages.some((s) => s.targets[platform] && canonicalPath(path.resolve(root, s.config)) === canonicalPath(configPath))) refuse("no required installed QA stage for this config");
}

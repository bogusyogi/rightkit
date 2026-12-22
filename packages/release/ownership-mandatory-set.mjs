#!/usr/bin/env node
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { loadTomlParse } from "./toml-parser.mjs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";
import { requiresDesktopAgentSurface } from "./ownership-applicability.mjs";
import { parsePnpmYaml, pnpmProjectDocument } from "./ownership-lockfiles.mjs";

const parseToml = (text) => loadTomlParse()(text);

const packageRoot = path.dirname(fileURLToPath(import.meta.url));
export const DATA_FILE = "ownership-mandatory-set.json";
export const loadData = () => JSON.parse(readFileSync(path.join(packageRoot, DATA_FILE), "utf8"));

const SKIP_DIRS = new Set(["node_modules", "target", ".git", "rk-snapshot", "vendor", "dist", "build", "examples", "fixtures", "benchmarks", ".pnpm-store"]);
const MAX_MANIFESTS = 2000;

export function lowerBound(spec) {
  if (typeof spec !== "string") return null;
  const s = spec.trim().replace(/^npm:(?:@[^@/]+\/)?[^@]+@/, "").trim();
  if (!s || /^(\*|latest|x)$/i.test(s)) return null;
  const part = (v) => (v === undefined || /[xX*]/.test(v) ? 0 : Number(v));
  const versionOf = (text) => {
    const m = /^v?(\d+)(?:\.(\d+|[xX*]))?(?:\.(\d+|[xX*]))?(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/.exec(text);
    if (m?.[4] && m[4].split(".").some((id) => !id || (/^\d+$/.test(id) && id.length > 1 && id.startsWith("0")))) return null;
    return m ? { major: Number(m[1]), minor: part(m[2]), patch: part(m[3]), pre: m[4] ?? null } : null;
  };
  const branchBound = (branch) => {
    const raw = branch.split(/[\s,]+/).filter(Boolean);
    const tokens = [];
    for (let i = 0; i < raw.length; i += 1) {
      if (/^(>=|<=|>|<|=|\^|~)$/.test(raw[i]) && i + 1 < raw.length) { tokens.push(raw[i] + raw[i + 1]); i += 1; }
      else tokens.push(raw[i]);
    }
    if (!tokens.length) return null;
    const lowers = [];
    let skipUpperEnd = false;
    for (const token of tokens) {
      if (token === "-") { skipUpperEnd = true; continue; }
      if (skipUpperEnd) { skipUpperEnd = false; continue; }
      if (/^(\*|x|latest)$/i.test(token)) continue;
      const m = /^(>=|<=|>|<|=|\^|~)?(.+)$/.exec(token);
      const version = m && versionOf(m[2]);
      if (!version) return null;
      if (m[1] === "<" || m[1] === "<=") continue;
      lowers.push(version);
    }
    return lowers.length ? lowers.reduce((best, v) => (compareVersions(v, best) > 0 ? v : best)) : null;
  };
  const branches = s.split("||").map((b) => b.trim());
  if (branches.some((b) => !b)) return null;
  const bounds = branches.map(branchBound);
  if (bounds.some((b) => b === null)) return null;
  return bounds.reduce((best, v) => (compareVersions(v, best) < 0 ? v : best));
}
export const parseVersion = lowerBound;
export function compareVersions(a, b) {
  for (const k of ["major", "minor", "patch"]) if (a[k] !== b[k]) return a[k] < b[k] ? -1 : 1;
  if (a.pre === b.pre) return 0;
  if (a.pre === null) return 1;
  if (b.pre === null) return -1;
  const left = a.pre.split("."), right = b.pre.split(".");
  for (let i = 0; i < Math.max(left.length, right.length); i += 1) {
    if (left[i] === undefined) return -1;
    if (right[i] === undefined) return 1;
    if (left[i] === right[i]) continue;
    const an = /^\d+$/.test(left[i]), bn = /^\d+$/.test(right[i]);
    if (an && bn) {
      const av = BigInt(left[i]), bv = BigInt(right[i]);
      if (av !== bv) return av < bv ? -1 : 1;
    } else if (an !== bn) return an ? -1 : 1;
    else return left[i] < right[i] ? -1 : 1;
  }
  return 0;
}
const show = (v) => `${v.major}.${v.minor}.${v.patch}${v.pre ? `-${v.pre}` : ""}`;

export function findManifests(root) {
  const found = [];
  const walk = (dir, depth) => {
    if (found.length >= MAX_MANIFESTS || depth > 8) return;
    let entries;
    try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const e of entries) {
      if (e.isSymbolicLink()) continue;
      const full = path.join(dir, e.name);
      if (e.isDirectory()) { if (!SKIP_DIRS.has(e.name) && !e.name.startsWith(".")) walk(full, depth + 1); }
      else if (e.name === "Cargo.toml" || e.name === "package.json") found.push(full);
    }
  };
  walk(root, 0);
  return found.sort();
}

const isNonRegistry = (v) => v && typeof v === "object" && ("path" in v || "git" in v);

export function readManifest(file, root) {
  const rel = path.relative(root, file).split(path.sep).join("/");
  const text = readFileSync(file, "utf8");
  const facts = [];
  let workspaceDeps;
  if (path.basename(file) === "Cargo.toml") {
    let doc;
    try { doc = parseToml(text); } catch (error) { return { rel, facts, error: `unparseable Cargo.toml: ${error.message}` }; }
    workspaceDeps = doc.workspace?.dependencies;
    const wsTable = workspaceDeps ?? {};
    const sections = (table, dev, target = null) => {
      for (const [section, isDev] of [["dependencies", dev], ["build-dependencies", dev], ["dev-dependencies", true]]) {
        for (const [key, raw] of Object.entries(table?.[section] ?? {})) add(key, raw, isDev, target);
      }
    };
    const add = (key, raw, dev, target) => {
      let value = raw;
      if (value && typeof value === "object" && value.workspace === true && wsTable[key] !== undefined) value = { ...(typeof wsTable[key] === "object" ? wsTable[key] : { version: wsTable[key] }), ...value };
      const name = typeof value === "object" && typeof value.package === "string" ? value.package : key;
      const spec = typeof value === "string" ? value : value?.version;
      const unresolved = raw && typeof raw === "object" && raw.workspace === true && wsTable[key] === undefined;
      facts.push({ target, optional: Boolean(value?.optional), owner: name, ecosystem: "cargo", kind: isNonRegistry(value) ? "override" : "registry", dev, spec: spec ?? null, via: isNonRegistry(value) ? ("path" in value ? "path dependency" : "git dependency") : "dependency", file: rel, ...(unresolved ? { inheritsWorkspace: key } : {}) });
    };
    sections(doc, false);
    for (const [target, table] of Object.entries(doc.target ?? {})) sections(table, false, target);
    for (const [key, raw] of Object.entries(wsTable)) {
      if (isNonRegistry(raw)) facts.push({ owner: typeof raw.package === "string" ? raw.package : key, ecosystem: "cargo", kind: "override", dev: false, spec: raw.version ?? null, via: "workspace.dependencies path/git", file: rel, declarationOnly: true });
    }
    for (const [registry, table] of Object.entries(doc.patch ?? {})) {
      for (const [key, raw] of Object.entries(table ?? {})) {
        if (isNonRegistry(raw)) facts.push({ owner: typeof raw.package === "string" ? raw.package : key, ecosystem: "cargo", kind: "override", dev: false, spec: null, via: `[patch.${registry}]`, file: rel, patch: true });
      }
    }
  } else {
    let doc;
    try { doc = JSON.parse(text); } catch (error) { return { rel, facts, error: `unparseable package.json: ${error.message}` }; }
    for (const [section, dev] of [["dependencies", false], ["optionalDependencies", false], ["peerDependencies", false], ["devDependencies", true]]) {
      for (const [name, spec] of Object.entries(doc[section] ?? {})) {
        const alias = typeof spec === "string" ? /^npm:((?:@[^@/]+\/)?[^@]+)@/.exec(spec) : null;
        const owner = alias ? alias[1] : name;
        const local = typeof spec === "string" && /^(workspace:|file:|link:|portal:|git\+|git:|github:|https?:)/.test(spec);
        facts.push({ declarationSection: section, optional: section === "optionalDependencies", peer: section === "peerDependencies", owner, ecosystem: "npm", kind: local ? "override" : "registry", dev, spec: typeof spec === "string" ? spec : null, via: local ? `${spec.split(":")[0]}: specifier` : "dependency", file: rel });
      }
    }
    for (const table of [doc.pnpm?.overrides, doc.overrides, doc.resolutions]) {
      for (const [key, spec] of Object.entries(table ?? {})) {
        if (typeof spec === "string" && /^(workspace:|file:|link:|portal:|git\+|github:)/.test(spec)) {
          facts.push({ owner: key.replace(/@[^@/]*$/, ""), ecosystem: "npm", kind: "override", dev: false, spec, via: "package override", file: rel, patch: true });
        }
      }
    }
  }
  return { rel, facts, workspaceDeps };
}

export function resolveWorkspaceInheritance(manifests) {
  const roots = manifests.filter((m) => m.workspaceDeps && Object.keys(m.workspaceDeps).length);
  for (const m of manifests) {
    for (const fact of m.facts) {
      if (!fact.inheritsWorkspace) continue;
      const dir = path.posix.dirname(m.rel);
      const owner = roots
        .filter((r) => r.workspaceDeps[fact.inheritsWorkspace] !== undefined)
        .filter((r) => { const rd = path.posix.dirname(r.rel); return rd === "." || dir === rd || dir.startsWith(`${rd}/`); })
        .sort((a, b) => path.posix.dirname(b.rel).length - path.posix.dirname(a.rel).length)[0];
      if (!owner) continue;
      const declared = owner.workspaceDeps[fact.inheritsWorkspace];
      const table = declared && typeof declared === "object" ? declared : { version: declared };
      fact.spec = table.version ?? null;
      fact.kind = isNonRegistry(table) ? "override" : "registry";
      if (isNonRegistry(table)) fact.via = "path" in table ? "path dependency" : "git dependency";
      if (typeof table.package === "string") fact.owner = table.package;
    }
  }
}

const CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index";
const fromCratesIo = (pkg) => pkg?.source === CRATES_IO && pkg.name.startsWith("rightkit-");

function nearestLock(root, file, name = "Cargo.lock") {
  for (let dir = path.posix.dirname(file); ; dir = path.posix.dirname(dir)) {
    const rel = dir === "." ? name : `${dir}/${name}`;
    if (existsSync(path.join(root, rel))) return rel;
    if (dir === ".") return null;
  }
}

// The RightKit crates the app reaches from its own runtime dependencies, each with the version its Cargo.lock holds. A walk
// starts at a published rightkit-* dependency and passes only through published rightkit-* crates, so a dev dependency, a
// path or git copy and a third-party crate carry nothing. Two versions of one crate: the lowest is the one judged.
export function carriedCargoOwners(root, facts) {
  const carried = new Map();
  const locks = new Map();
  for (const fact of facts) {
    if (fact.ecosystem !== "cargo" || fact.kind !== "registry" || fact.dev || !fact.owner.startsWith("rightkit-")) continue;
    const lock = nearestLock(root, fact.file);
    if (!lock) continue;
    if (!locks.has(lock)) {
      let packages = [];
      try { packages = parseToml(readFileSync(path.join(root, lock), "utf8")).package ?? []; } catch { packages = []; }
      locks.set(lock, packages);
    }
    const packages = locks.get(lock);
    const wanted = lowerBound(fact.spec);
    const queue = packages.filter((pkg) => pkg.name === fact.owner && fromCratesIo(pkg) && wanted && compareVersions(lowerBound(pkg.version), wanted) >= 0);
    const seen = new Set(queue);
    while (queue.length) {
      for (const entry of queue.shift().dependencies ?? []) {
        const [name, version] = entry.split(" ");
        for (const pkg of packages) {
          if (pkg.name !== name || (version && pkg.version !== version) || !fromCratesIo(pkg) || seen.has(pkg)) continue;
          seen.add(pkg);
          queue.push(pkg);
          const best = carried.get(name);
          if (!best || compareVersions(lowerBound(pkg.version), lowerBound(best.version)) < 0) carried.set(name, { version: pkg.version, through: fact.owner, lock });
        }
      }
    }
  }
  return carried;
}

// The app check judges an exported tree, which holds no .git; a checkout answers with the bytes of its last commit.
function committedText(root, rel) {
  const git = (...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024, stdio: ["ignore", "pipe", "ignore"] });
  try { git("rev-parse", "--is-inside-work-tree"); } catch { return readFileSync(path.join(root, rel), "utf8"); }
  try { return git("show", `HEAD:./${rel}`); } catch { return null; }
}

function readPnpmLock(root, rel) {
  try {
    const text = committedText(root, rel);
    const lock = text === null ? null : parsePnpmYaml(pnpmProjectDocument(text));
    return lock && /^9(?:\.|$)/.test(String(lock.lockfileVersion)) && lock.importers ? lock : null;
  } catch { return null; }
}

// The @rightkit packages the app reaches from its own runtime dependencies, each with the version its committed
// pnpm-lock.yaml holds: the npm side of carriedCargoOwners, with the same limits. An optional peer carries nothing, and a
// package the app itself lists only for development is not carried, because pnpm hands that copy to whoever asks for the peer.
export function carriedNpmOwners(root, facts) {
  const carried = new Map();
  const locks = new Map();
  const published = (lock, name, ref) => {
    if (!name.startsWith("@rightkit/") || typeof ref !== "string" || !/^\d/.test(ref)) return null;
    const version = ref.split("(")[0], resolution = lock.packages?.[`${name}@${version}`]?.resolution;
    return resolution?.integrity && !resolution.tarball && !resolution.directory && !resolution.type ? { id: `${name}@${ref}`, name, version } : null;
  };
  const npm = facts.filter((fact) => fact.ecosystem === "npm");
  for (const fact of npm) {
    if (fact.kind !== "registry" || fact.dev || fact.peer) continue;
    const rel = nearestLock(root, fact.file, "pnpm-lock.yaml");
    if (!rel) continue;
    if (!locks.has(rel)) locks.set(rel, readPnpmLock(root, rel));
    const lock = locks.get(rel);
    if (!lock) continue;
    const importer = lock.importers[path.posix.relative(path.posix.dirname(rel), path.posix.dirname(fact.file)) || "."];
    const direct = importer?.dependencies?.[fact.owner];
    const start = direct?.specifier === fact.spec ? published(lock, fact.owner, direct.version) : null;
    if (!start) continue;
    const devOnly = new Set(npm.filter((f) => f.file === fact.file && f.dev).map((f) => f.owner));
    const queue = [start], seen = new Set([start.id]);
    while (queue.length) {
      for (const [name, ref] of Object.entries(lock.snapshots?.[queue.shift().id]?.dependencies ?? {})) {
        const pkg = published(lock, name, ref);
        if (!pkg || devOnly.has(name) || seen.has(pkg.id)) continue;
        seen.add(pkg.id);
        queue.push(pkg);
        const best = carried.get(name);
        if (!best || compareVersions(lowerBound(pkg.version), lowerBound(best.version)) < 0) carried.set(name, { version: pkg.version, through: fact.owner, lock: rel });
      }
    }
  }
  return carried;
}

function requirements(rows) {
  const map = new Map();
  for (const row of rows) for (const o of row.owners) {
    const key = `${o.ecosystem}:${o.name}`;
    const cur = map.get(key) ?? { ...o, rows: [] };
    if (compareVersions(lowerBound(o.min), lowerBound(cur.min)) > 0) cur.min = o.min;
    cur.allowDev = Boolean(cur.allowDev || o.allowDev);
    cur.rows.push(row.id);
    map.set(key, cur);
  }
  return map;
}

function judge(req, facts) {
  const mine = facts.filter((f) => f.owner === req.name && f.ecosystem === req.ecosystem);
  const overrides = mine.filter((f) => f.kind === "override");
  const counted = mine.filter((f) => f.kind === "registry" && (req.allowDev || !f.dev));
  const devOnly = !counted.length && mine.some((f) => f.kind === "registry" && f.dev);
  const min = lowerBound(req.min);
  const base = { evidenceKind: "declaration", qualification: "unverified", activeTarget: null, lockResolution: null, productionUse: null, declarations: mine.map((f) => ({ file: f.file, spec: f.spec, dev: f.dev, target: f.target ?? null, optional: f.optional ?? false, peer: f.peer ?? false })), owner: req.name, ecosystem: req.ecosystem, rows: [...new Set(req.rows)], required: req.min };
  const bounds = counted.map((f) => ({ f, v: lowerBound(f.spec) }));
  const best = bounds.filter((b) => b.v).sort((a, b) => compareVersions(b.v, a.v))[0];
  const declaredAt = best ? show(best.v) : null;
  const registryExempt = req.registry === false;
  if (overrides.length && !registryExempt) {
    return { ...base, status: "not-on-registry", declared: declaredAt, evidence: overrides.map((f) => `${f.file}: ${f.via}${f.spec ? ` (${f.spec})` : ""}`) };
  }
  if (!counted.length && !(registryExempt && overrides.length)) {
    return { ...base, status: "missing", declared: null, evidence: devOnly ? ["declared only under dev-dependencies"] : [] };
  }
  if (!counted.length) return { ...base, status: "ok", declared: "path/git (registry not required)", evidence: overrides.map((f) => `${f.file}: ${f.via}`) };
  if (!best) return { ...base, status: "below-required", declared: null, evidence: counted.map((f) => `${f.file}: version not provable from ${JSON.stringify(f.spec)}`) };
  if (compareVersions(best.v, min) < 0) return { ...base, status: "below-required", declared: declaredAt, evidence: [`${best.f.file}: ${best.f.spec} < ${req.min}`] };
  return { ...base, status: "ok", declared: declaredAt, evidence: [] };
}

const entrypointFile = (entry) => entry.split(/#|::/)[0];
const looksLikePath = (text) => /[\\/]/.test(text) || /\.[A-Za-z0-9]+$/.test(text);

export function validateApplicabilityRecord(id, raw, { spec, root }) {
  const result = { row: id, status: "unrecorded", role: null, entrypoints: [], unverifiedEntrypoints: 0, problems: [] };
  if (raw === undefined) return result;
  const bad = (reason) => result.problems.push(`${id}: ${reason}`);
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) { bad("applicability record must be an object { role, entrypoints }"); result.status = "invalid"; return result; }
  const extra = Object.keys(raw).filter((key) => key !== "role" && key !== "entrypoints");
  if (extra.length) bad(`unknown applicability record key(s): ${extra.join(", ")}`);
  const roles = spec?.roles ?? [];
  if (!roles.includes(raw.role)) bad(`role must be one of ${roles.join("|")}, got ${JSON.stringify(raw.role)}`);
  else result.role = raw.role;
  if (!Array.isArray(raw.entrypoints)) bad("entrypoints must be an array");
  else {
    const seen = new Set();
    for (const entry of raw.entrypoints) {
      if (typeof entry !== "string" || !entry.trim()) { bad("every entrypoint must be a non-empty string"); continue; }
      const text = entry.trim();
      if (seen.has(text)) { bad(`entrypoint ${JSON.stringify(text)} is listed twice`); continue; }
      seen.add(text);
      result.entrypoints.push(text);
      const file = entrypointFile(text);
      if (!file) { bad(`entrypoint ${JSON.stringify(text)} names no file or symbol`); continue; }
      if (!looksLikePath(file)) { result.unverifiedEntrypoints += 1; continue; }
      const normalized = file.replace(/\\/g, "/");
      if (path.isAbsolute(file) || /^[A-Za-z]:/.test(file) || normalized.split("/").includes("..")) { bad(`entrypoint ${JSON.stringify(text)} must be a relative path inside the app`); continue; }
      let isFile = false;
      try { isFile = statSync(path.join(root, normalized)).isFile(); } catch {  }
      if (!isFile) bad(`entrypoint ${JSON.stringify(text)}: file not found under the app root`);
    }
    if (result.role === "absent" && raw.entrypoints.length) bad("role absent must list no entrypoints");
    if (result.role && result.role !== "absent" && !raw.entrypoints.length) bad(`role ${result.role} needs at least one real entrypoint`);
  }
  result.status = result.problems.length ? "invalid" : "recorded";
  return result;
}

const REAL_DATE = /^\d{4}-\d{2}-\d{2}$/;
function isRealDate(text) {
  if (typeof text !== "string" || !REAL_DATE.test(text)) return false;
  const date = new Date(`${text}T00:00:00Z`);
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === text;
}
const todayOf = (now) => (now instanceof Date ? now : new Date()).toISOString().slice(0, 10);

export function notApplicableEntry(id, value) {
  const reason = typeof value === "string" ? value : value && typeof value === "object" && !Array.isArray(value) ? value.reason : undefined;
  if (typeof reason !== "string" || reason.trim().length < 10) return { problem: `${id}: N/A declaration needs a reason (>= 10 chars); ignored` };
  if (typeof value === "string") return { reason: reason.trim(), issue: null, expires: null };
  const extra = Object.keys(value).filter((key) => key !== "reason" && key !== "issue" && key !== "expires");
  if (extra.length) return { problem: `${id}: N/A declaration has unknown key(s) ${extra.join(", ")}; ignored` };
  if (value.issue !== undefined && (typeof value.issue !== "string" || !value.issue.trim())) return { problem: `${id}: N/A declaration issue must be a non-empty string; ignored` };
  if (value.expires !== undefined && !isRealDate(value.expires)) return { problem: `${id}: N/A declaration expires must be a real YYYY-MM-DD date; ignored` };
  return { reason: reason.trim(), issue: value.issue?.trim() ?? null, expires: value.expires ?? null };
}

export function loadAppDeclaration(root, data) {
  const file = path.join(root, data.appDeclarationFile);
  if (!existsSync(file)) return { app: null, profile: data.defaultProfile, notApplicable: {}, notApplicableDetail: {}, records: {}, problems: [] };
  const problems = [];
  let doc = {};
  try { doc = JSON.parse(readFileSync(file, "utf8")); } catch (error) { problems.push(`${data.appDeclarationFile} unparseable: ${error.message}`); }
  const notApplicable = {};
  const notApplicableDetail = {};
  for (const [id, value] of Object.entries(doc.notApplicable ?? {})) {
    const entry = notApplicableEntry(id, value);
    if (entry.problem) { problems.push(entry.problem); continue; }
    notApplicable[id] = entry.reason;
    notApplicableDetail[id] = { issue: entry.issue, expires: entry.expires };
  }
  const records = {};
  for (const id of Object.keys(data.applicabilityRecords ?? {})) if (doc && typeof doc === "object" && Object.hasOwn(doc, id)) records[id] = doc[id];
  const app = typeof doc?.app === "string" && doc.app.trim() ? doc.app.trim() : null;
  return { app, profile: doc.profile ?? data.defaultProfile, notApplicable, notApplicableDetail, records, problems };
}

export function ratifyNotApplicable(declaration, { data, now } = {}) {
  const today = todayOf(now);
  const amendment = declaration.app && data?.appAmendments ? data.appAmendments[declaration.app] : undefined;
  const proposed = amendment?.status === "proposed";
  const live = amendment && !proposed && amendment.profile === declaration.profile && amendment.notApplicable && typeof amendment.notApplicable === "object" ? amendment.notApplicable : {};
  const ratified = {}, unratified = {};
  for (const [id, reason] of Object.entries(declaration.notApplicable)) {
    const expires = declaration.notApplicableDetail?.[id]?.expires ?? null;
    const ruling = live[id];
    const why = id === "M22" && requiresDesktopAgentSurface(declaration.app, declaration.profile, data)
      ? "RightKit #994 requires a headless release CLI for every active desktop app"
      : !declaration.app ? `${data.appDeclarationFile} names no "app"`
      : !amendment ? `appAmendments has no entry for "${declaration.app}"`
      : proposed ? `appAmendments.${declaration.app} is a proposal (status "proposed"), not a ratified ruling`
      : typeof ruling !== "string" || ruling.trim() !== reason.trim() ? `appAmendments.${declaration.app} (profile ${amendment.profile}) has no ruling for ${id} with this reason verbatim for profile ${declaration.profile}`
      : expires && expires < today ? `the declaration expired on ${expires} (today ${today}, UTC)`
      : null;
    if (why) unratified[id] = why; else ratified[id] = reason;
  }
  return { ratified, unratified };
}

export function pendingAppliesTo(row, active) {
  return row.profile === "all" || (Array.isArray(row.profile) ? row.profile.includes(active) : row.profile === active);
}

export function checkApp(root, { data = loadData(), profile, amendments = [], declaration: override = null, now } = {}) {
  const name = path.basename(root);
  if (!existsSync(root) || !statSync(root).isDirectory()) return { app: name, root, scanned: false, profile: profile ?? data.defaultProfile, owners: [], pending: [], notApplicable: [], problems: ["app root missing"], violations: 0 };
  let declaration = override ?? loadAppDeclaration(root, data);
  const active = profile ?? declaration.profile;
  const problems = [...declaration.problems];
  if (!override) {
    const { ratified, unratified } = ratifyNotApplicable(declaration, { data, now });
    for (const [id, why] of Object.entries(unratified)) problems.push(`${id}: notApplicable.${id} is not a ratified ruling (${why}); the row still applies`);
    declaration = { ...declaration, notApplicable: ratified };
  }
  if (!data.profiles[active]) problems.push(`unknown profile "${active}"`);
  const rows = data.rows.filter((r) => r.profile === active).map((r) => ({ ...r, owners: [...r.owners] }));
  for (const key of amendments) {
    const amendment = data.amendments?.[key];
    if (!amendment) { problems.push(`unknown amendment "${key}"`); continue; }
    for (const extra of amendment.rows.filter((r) => r.profile === active)) {
      const row = rows.find((r) => r.id === extra.id);
      if (row) row.owners.push(...extra.owners);
    }
  }
  const notApplicable = Object.entries(declaration.notApplicable).map(([id, reason]) => ({ row: id, reason }));
  const applicable = rows.filter((r) => !(r.id in declaration.notApplicable));
  const manifests = findManifests(root).map((f) => readManifest(f, root));
  resolveWorkspaceInheritance(manifests);
  for (const m of manifests) if (m.error) problems.push(`${m.rel}: ${m.error}`);
  const facts = manifests.flatMap((m) => m.facts);
  const pending = data.pendingRows.filter((r) => pendingAppliesTo(r, active)).map((r) => ({
    row: r.id, name: r.name, status: "owner-pending", note: r.ownerPending,
    candidateOwners: r.id in declaration.notApplicable ? [] : (r.pendingOwners ?? []).map((o) => {
      const judged = judge({ ...o, rows: [r.id] }, facts);
      return { owner: judged.owner, ecosystem: judged.ecosystem, rows: judged.rows, required: judged.required, declared: judged.declared, declarationStatus: judged.status, evidence: judged.evidence, enforced: false };
    }),
  }));
  const applicability = {};
  for (const [id, spec] of Object.entries(data.applicabilityRecords ?? {})) {
    const record = validateApplicabilityRecord(id, declaration.records[id], { spec, root });
    applicability[id] = record;
    problems.push(...record.problems);
    const declaredNa = id in declaration.notApplicable;
    if (id === "M22" && requiresDesktopAgentSurface(declaration.app ?? name, active, data)) {
      if (record.role !== "host" && record.role !== "both") problems.push(`${id}: headless release CLI host is required (RightKit #994); current role is ${record.role ?? "unrecorded"}`);
    } else if (record.role === "absent" && !declaredNa) {
      problems.push(`${id}: applicability role is absent but notApplicable.${id} is not declared; the ${id} row still applies until the app declares it not applicable with a reason`);
    }
    if (record.role && record.role !== "absent" && declaredNa) problems.push(`${id}: notApplicable.${id} is declared but the applicability record says role ${record.role}`);
  }
  // A row's successor stands in for all of its owners once the app declares it.
  for (const row of applicable) {
    const successor = (row.satisfiedBy ?? []).filter((o) => judge({ ...o, rows: [row.id] }, facts).status === "ok");
    if (successor.length) row.owners = successor;
  }
  // An owner the app reaches through a published RightKit package counts as if the app declared it.
  const carried = { cargo: carriedCargoOwners(root, facts), npm: carriedNpmOwners(root, facts) };
  const owners = [...requirements(applicable).values()].map((req) => {
    const result = judge(req, facts);
    const via = result.status === "missing" ? carried[req.ecosystem]?.get(req.name) : undefined;
    // `or`: another RightKit package that does this owner's work in the row; it is judged by the same rule,
    // so one the app reaches through a published RightKit package counts too.
    const reached = (o) => {
      const held = carried[o.ecosystem]?.get(o.name);
      return held && compareVersions(lowerBound(held.version), lowerBound(o.min)) >= 0 ? { owner: o.name, status: "ok", declared: held.version } : undefined;
    };
    const other = result.status === "missing" && !via ? (req.or ?? []).map((o) => { const own = judge({ ...o, rows: req.rows }, facts); return own.status === "missing" ? reached(o) ?? own : own; }).find((r) => r.status === "ok") : undefined;
    if (other) return { ...result, status: "ok", declarationStatus: "ok", declared: other.declared, evidence: [`${other.owner} ${other.declared} stands in for ${req.name}`] };
    if (!via) return { ...result, declarationStatus: result.status };
    const status = compareVersions(lowerBound(via.version), lowerBound(req.min)) >= 0 ? "ok" : "below-required";
    return { ...result, status, declarationStatus: status, declared: via.version, lockResolution: via.version, carriedBy: via.through, evidence: [`${via.lock}: ${via.version} through ${via.through}`] };
  });
  const profileStatus = !data.profiles[active] ? "unknown-profile" : (data.profiles[active].ratified === false || !data.rows.some((r) => r.profile === active)) ? "unratified" : null;
  if (profileStatus) {
    problems.push(`profile "${active}" is ${profileStatus === "unratified" ? "unratified or has no rows" : "unknown"}; no mandatory set is checked`);
    owners.push({ owner: `profile:${active}`, ecosystem: "profile", rows: [], required: "ratified profile", status: profileStatus, declared: null, evidence: ["an app may not select a profile that is not ratified"] });
  }
  const violations = owners.filter((o) => o.status !== "ok").length;
  return { app: name, root, scanned: true, profile: active, manifests: manifests.length, owners, pending, applicability, notApplicable, problems, violations };
}

export function checkApps(roots, options = {}) {
  const data = options.data ?? loadData();
  const apps = roots.map((r) => checkApp(r, { ...options, data }));
  return { schema: 1, mode: options.enforce ? "enforce" : "report", amendments: options.amendments ?? [], apps, failed: apps.some((a) => !a.scanned || a.violations > 0) };
}

export function renderText(report) {
  const out = [`ownership-mandatory (${report.mode}) — Table 1 owner declarations (active-target, lock & production qualification unverified)`];
  for (const app of report.apps) {
    const count = (s) => app.owners.filter((o) => o.status === s).length;
    out.push("", `${app.app} [${app.profile}] ${app.scanned ? `ok=${count("ok")} missing=${count("missing")} below-required=${count("below-required")} not-on-registry=${count("not-on-registry")}` : "UNSCANNED"}`
      + (app.pending.length ? ` pending=${app.pending.map((p) => p.row).join(",")}` : "") + (app.notApplicable.length ? ` n/a=${app.notApplicable.map((n) => n.row).join(",")}` : ""));
    for (const o of app.owners.filter((x) => x.status !== "ok")) out.push(`  ${o.status.padEnd(15)} ${o.owner} (${o.rows.join(",")}) requires ${o.required}${o.declared ? `, declared ${o.declared}` : ""}${o.evidence.length ? ` — ${o.evidence.join("; ")}` : ""}`);
    for (const p of app.pending) for (const c of p.candidateOwners ?? []) if (c.declarationStatus !== "ok") out.push(`  not-enforced    ${p.row} ${c.declarationStatus} ${c.owner} requires ${c.required}${c.declared ? `, declared ${c.declared}` : ""} (owner-pending: report only)`);
    for (const record of Object.values(app.applicability ?? {})) if (record.status !== "unrecorded") out.push(`  applicability   ${record.row} ${record.status}${record.role ? ` role=${record.role}` : ""} entrypoints=${record.entrypoints.length}${record.unverifiedEntrypoints ? ` (${record.unverifiedEntrypoints} unverified symbol)` : ""}`);
    for (const n of app.notApplicable) out.push(`  n/a             ${n.row}: ${n.reason}`);
    for (const p of app.problems) out.push(`  problem         ${p}`);
  }
  out.push("", `${report.apps.filter((a) => !a.scanned || a.violations).length}/${report.apps.length} apps fail the mandatory set${report.mode === "enforce" ? "" : " (report mode: exit 0)"}`);
  return `${out.join("\n")}\n`;
}

const flags = (args, name) => args.flatMap((a, i) => (a === name ? [args[i + 1]] : []));
export async function main(args, io = {}) {
  const stdout = io.stdout ?? process.stdout, stderr = io.stderr ?? process.stderr;
  const data = loadData();
  const workspace = path.resolve(flags(args, "--workspace")[0] ?? path.resolve(packageRoot, "../../.."));
  const requested = flags(args, "--app");
  const roots = (requested.length ? requested : data.defaultApps).map((a) => (path.isAbsolute(a) || a.includes(path.sep) ? path.resolve(a) : path.join(workspace, a)));
  const amendments = flags(args, "--amendment").map((a) => a.replace(/^v?/, "v"));
  const profile = flags(args, "--profile")[0];
  if (profile && !data.profiles[profile]) { stderr.write(`[right-release] ownership-mandatory: unknown profile "${profile}"\n`); return 2; }
  const unknownAmendment = amendments.find((a) => !data.amendments?.[a]);
  if (unknownAmendment) { stderr.write(`[right-release] ownership-mandatory: unknown amendment "${unknownAmendment}"\n`); return 2; }
  const report = checkApps(roots, { data, profile, amendments, enforce: args.includes("--enforce") });
  stdout.write(args.includes("--json") ? `${JSON.stringify(report, null, 2)}\n` : renderText(report));
  return args.includes("--enforce") && report.failed ? 1 : 0;
}

const realOrSelf = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  try { process.exitCode = await main(process.argv.slice(2)); }
  catch (error) { console.error(`[right-release] ownership-mandatory: ${error.message}`); process.exitCode = 1; }
}

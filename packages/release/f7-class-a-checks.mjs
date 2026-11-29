// F7 Class A missing checks & Amendment 1.1 compile-vs-package admission separation.
// File-only rules stay offline and deterministic (no online registry fetch and no sealed-version
// bump check on --to check / --to compile); live readiness probes take no lease and admit nothing.
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { spawnSync as backgroundSpawnSync } from "./background-process.mjs";

let tomlParse;
const parseToml = (text) => (tomlParse ??= createRequire(import.meta.url)("smol-toml").parse)(String(text ?? ""));

const SKIPPED_TREE = /(^|\/)(node_modules|vendor|target)\//;
const FIXTURE_TREE = /(^|\/)(?:fixtures?|ci\/consumers|__fixtures__|test-fixtures)\//;
const STRICTNESS = Object.freeze({ allow: 0, warn: 1, deny: 2, forbid: 3 });

const dirOf = (file) => path.posix.dirname(file);
const underDir = (file, dir) => dir === "." || file === dir || file.startsWith(`${dir}/`);
const normPath = (p) => String(p ?? "").replaceAll("\\", "/");
const stripVersionOps = (v) => String(v ?? "").trim().replace(/^[=^~]+\s*/, "").split(/\s*,/)[0].trim();

/** Amendment 1.1 (GATE-CONTRACT.md:18): sealed-version & registry admission run on package/qualify/release only, never --to compile. */
export function shouldRunPackageAdmission({ stages = [], mobile = false, platform = process.platform, platforms = ["win", "mac"] } = {}) {
  if (mobile || !platforms.includes(platform)) return false;
  return stages.includes("package") || stages.includes("qualify") || stages.includes("release");
}

/** True when any release config in `configFiles` declares a `targets.mac` section. */
export function hasMacReleaseTarget(root, configFiles, readFile = (f) => fs.readFileSync(f, "utf8")) {
  for (const file of configFiles) {
    const raw = readSafe(root, file, readFile);
    if (raw === null) continue;
    if (file.endsWith(".json")) {
      try { if (JSON.parse(raw.replace(/^\uFEFF/, ""))?.targets?.mac) return true; } catch { /* ignore */ }
    } else {
      const clean = blankJsComments(raw);
      const m = /\btargets\s*:\s*\{/.exec(clean);
      const block = m ? braceBlock(clean, m.index + m[0].length - 1) : "";
      if (/\bmac\s*:/.test(block)) return true;
    }
  }
  return false;
}

function readSafe(root, file, readFile) {
  try { return String(readFile(path.join(root, ...file.split("/")))); } catch { return null; }
}

/** Blank line/block comments outside string literals in legacy .mjs config text so static parsing ignores comments safely. */
function blankJsComments(text) {
  let out = ""; let quote = null; let lineComment = false; let blockComment = false;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i]; const next = text[i + 1];
    if (lineComment) { if (ch === "\n") { lineComment = false; out += "\n"; } else out += " "; continue; }
    if (blockComment) { if (ch === "*" && next === "/") { blockComment = false; out += "  "; i += 1; } else out += ch === "\n" ? "\n" : " "; continue; }
    if (quote) {
      out += ch;
      if (ch === "\\" && i + 1 < text.length) { out += text[++i]; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "/" && next === "/") { lineComment = true; out += "  "; i += 1; continue; }
    if (ch === "/" && next === "*") { blockComment = true; out += "  "; i += 1; continue; }
    if (ch === '"' || ch === "'" || ch === "`") quote = ch;
    out += ch;
  }
  return out;
}

/** Balanced `{ ... }` slice starting at openBrace offset, or "". */
function braceBlock(text, openBrace) {
  let depth = 0; let quote = null;
  for (let i = openBrace; i < text.length; i += 1) {
    const ch = text[i];
    if (quote) {
      if (ch === "\\" && i + 1 < text.length) { i += 1; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") { quote = ch; continue; }
    if (ch === "{") depth += 1;
    else if (ch === "}") { depth -= 1; if (depth === 0) return text.slice(openBrace, i + 1); }
  }
  return "";
}

/** Statically extract `qa.version` from right-release.config.json or right-release.config.mjs without executing JS. */
export function extractQaConfigVersion(file, rawText) {
  if (typeof rawText !== "string") return null;
  if (file.endsWith(".json")) {
    try {
      const cfg = JSON.parse(rawText.replace(/^\uFEFF/, ""));
      return typeof cfg?.qa?.version === "string" ? cfg.qa.version.trim() : null;
    } catch { return null; }
  }
  const clean = blankJsComments(rawText);
  const m = /\bqa\s*:\s*\{/.exec(clean);
  if (!m) return null;
  const block = braceBlock(clean, m.index + m[0].length - 1);
  if (!block) return null;
  const v = /(?:^|[{,\s])version\s*:\s*(["'])([^"']+)\1/.exec(block);
  return v ? v[2].trim() : null;
}

function collectRightkitQaSpecs(doc) {
  const specs = [];
  const tables = [
    ["dependencies", doc?.dependencies],
    ["dev-dependencies", doc?.["dev-dependencies"]],
    ["build-dependencies", doc?.["build-dependencies"]],
    ["workspace.dependencies", doc?.workspace?.dependencies],
    ...Object.entries(doc?.target ?? {}).flatMap(([target, t]) => [
      [`target.${target}.dependencies`, t?.dependencies],
      [`target.${target}.dev-dependencies`, t?.["dev-dependencies"]],
      [`target.${target}.build-dependencies`, t?.["build-dependencies"]],
    ]),
  ];
  for (const [section, tbl] of tables) {
    if (!tbl || typeof tbl !== "object") continue;
    for (const [key, val] of Object.entries(tbl)) {
      const pkg = val && typeof val === "object" && typeof val.package === "string" ? val.package : key;
      if (pkg !== "rightkit-qa") continue;
      if (typeof val === "string") specs.push({ section, raw: val, workspace: false });
      else if (val && typeof val === "object") specs.push({ section, raw: typeof val.version === "string" ? val.version : null, workspace: val.workspace === true });
    }
  }
  return specs;
}

/**
 * F7: Compare declared `qa.version` in right-release.config.(json|mjs) against `rightkit-qa` crate pins in Cargo.toml
 * within each app scope (catches e.g. CodeRight config 0.10.15 vs Cargo.toml 0.10.17).
 */
export function qaRunnerVersionProblems({ root, files, readFile = (f) => fs.readFileSync(f, "utf8") }) {
  const problems = [];
  const normFiles = files.map(normPath);
  const manifests = new Map();
  for (const f of normFiles.filter((x) => /(^|\/)Cargo\.toml$/.test(x) && !SKIPPED_TREE.test(x) && !FIXTURE_TREE.test(x))) {
    const raw = readSafe(root, f, readFile);
    if (raw === null) continue;
    try { manifests.set(f, parseToml(raw)); } catch { /* toml-parse reports parse failures */ }
  }
  const workspaceQaVersion = (fromDir) => {
    for (let dir = fromDir; ; dir = dirOf(dir)) {
      const candidate = dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`;
      const doc = manifests.get(candidate);
      const wsSpec = doc?.workspace?.dependencies?.["rightkit-qa"];
      if (wsSpec) {
        if (typeof wsSpec === "string") return wsSpec;
        if (typeof wsSpec?.version === "string") return wsSpec.version;
      }
      if (dir === "." || !dir.includes("/") && dir === ".") break;
      if (dir === ".") break;
    }
    return null;
  };
  const configs = normFiles.filter((f) => /(^|\/)right-release\.config\.(?:json|mjs)$/.test(f) && !SKIPPED_TREE.test(f) && !FIXTURE_TREE.test(f)).sort();
  for (const cfgFile of configs) {
    const rawCfg = readSafe(root, cfgFile, readFile);
    const qaVersion = extractQaConfigVersion(cfgFile, rawCfg);
    if (!qaVersion) continue;
    const expected = stripVersionOps(qaVersion);
    const appDir = dirOf(cfgFile);
    for (const [tomlFile, doc] of manifests) {
      if (!underDir(tomlFile, appDir)) continue;
      for (const spec of collectRightkitQaSpecs(doc)) {
        const rawVer = spec.raw ?? (spec.workspace ? workspaceQaVersion(dirOf(tomlFile)) : null);
        if (!rawVer) continue;
        const actual = stripVersionOps(rawVer);
        if (actual && actual !== expected) {
          problems.push(`${cfgFile}: qa.version is ${JSON.stringify(qaVersion)} (${expected}) but ${tomlFile} [${spec.section}] declares rightkit-qa ${JSON.stringify(rawVer)} (${actual})`);
        }
      }
    }
  }
  return problems;
}

const SIGNING_RECEIPT_PATH = /(^|\/)\.right-release\/(?!\.gitkeep$)/i;
const SIGNING_RECEIPT_NAME = /(?:^|\/)(?:signing-receipt[^/]*|[^/]*\.sig-receipt|mac-signing-receipt|win-signing-receipt)\.json$/i;
const TEST_FILE = /\.test\.[cm]?[jt]s$/;

/** F7: Refuse tracked/staged signing receipts or `.right-release/` build state inside the checked commit/snapshot. */
export function signingReceiptInSnapshotProblems({ root, files, readFile = (f) => fs.readFileSync(f, "utf8") }) {
  const problems = [];
  for (const rawFile of files) {
    const file = normPath(rawFile);
    if (SKIPPED_TREE.test(file) || FIXTURE_TREE.test(file) || TEST_FILE.test(file)) continue;
    if (SIGNING_RECEIPT_PATH.test(file) || SIGNING_RECEIPT_NAME.test(file)) {
      problems.push(`${file}: signing receipt or sealed .right-release state tracked inside commit/snapshot (remove it from versioned source)`);
      continue;
    }
    if (file.endsWith(".receipt.json")) {
      const text = readSafe(root, file, readFile);
      if (text !== null) {
        try {
          const doc = JSON.parse(text.replace(/^\uFEFF/, ""));
          if (doc && typeof doc === "object" && (typeof doc.signingContract === "string" || typeof doc.installerSha256 === "string" || Array.isArray(doc.sealedFiles))) {
            problems.push(`${file}: sealed signing receipt (${doc.signingContract ?? "sealed artifact"}) tracked inside commit/snapshot`);
          }
        } catch { /* json-parse catches broken JSON */ }
      }
    }
  }
  return problems;
}

const lintLevel = (v) => (typeof v === "string" ? v : v && typeof v === "object" && typeof v.level === "string" ? v.level : null);

/**
 * F7: Check RightKit version feed (`rightkit-versions.json`, offline schema + `@rightkit/lint` entry + session copy parity)
 * and `@rightkit/lint` rule table (`rules/rust.toml` + `[workspace.lints]` / `rightkitLint` tables in workspaces that configure them).
 * Never touches network registries and never enforces sealed-version bumps on compile (Amendment 1.1).
 */
export function rightkitFeedAndLintTableProblems({ root, files, tier = "compile", readFile = (f) => fs.readFileSync(f, "utf8"), lintRulesText = null }) {
  const problems = [];
  const normFiles = files.map(normPath);
  const hasFile = (f) => normFiles.includes(f);

  // 1. RightKit version feed consistency (offline file checks only)
  const feedPath = "packages/release/rightkit-versions.json";
  if (hasFile(feedPath)) {
    const rawFeed = readSafe(root, feedPath, readFile);
    if (rawFeed === null) {
      problems.push(`${feedPath}: missing or unreadable`);
    } else {
      let feed;
      try { feed = JSON.parse(rawFeed.replace(/^\uFEFF/, "")); }
      catch (e) { problems.push(`${feedPath}: invalid JSON (${e.message})`); feed = null; }
      if (feed) {
        if (feed.schema !== 2) problems.push(`${feedPath}: schema must be 2 (got ${JSON.stringify(feed.schema)})`);
        for (const key of ["npm", "cargo", "stagedNpm", "stagedCargo"]) {
          if (!feed[key] || typeof feed[key] !== "object" || Array.isArray(feed[key])) problems.push(`${feedPath}: missing object "${key}"`);
        }
        if (!feed.registry || typeof feed.registry !== "object" || !feed.registry.npm || !feed.registry.cargo) {
          problems.push(`${feedPath}: missing registry.{npm,cargo} maps`);
        }
        const lintVersion = feed.stagedNpm?.["@rightkit/lint"] ?? feed.registry?.npm?.["@rightkit/lint"] ?? null;
        if (!lintVersion && !(Array.isArray(feed.npm?.["@rightkit/lint"]) && feed.npm["@rightkit/lint"].length)) {
          problems.push(`${feedPath}: missing "@rightkit/lint" version entry in stagedNpm or npm feed`);
        }
        if (hasFile("packages/lint/package.json")) {
          try {
            const lintPkg = JSON.parse(readSafe(root, "packages/lint/package.json", readFile) ?? "{}");
            if (lintPkg.version && feed.stagedNpm?.["@rightkit/lint"] && feed.stagedNpm["@rightkit/lint"] !== lintPkg.version) {
              problems.push(`${feedPath}: stagedNpm["@rightkit/lint"] is ${JSON.stringify(feed.stagedNpm["@rightkit/lint"])} but packages/lint/package.json is ${JSON.stringify(lintPkg.version)}`);
            }
          } catch { /* json-parse handles malformed package.json */ }
        }
        const sessionCopy = "packages/build-control-policy/src/ownership-session-versions.json";
        if (hasFile(sessionCopy)) {
          const copyText = readSafe(root, sessionCopy, readFile);
          if (copyText !== rawFeed) problems.push(`${sessionCopy}: out of sync with ${feedPath} (run node packages/release/rightkit-sync.mjs copies)`);
        }
      }
    }
  }

  // 2. @rightkit/lint rule table validation (offline TOML check)
  let rawRules = hasFile("packages/lint/rules/rust.toml") ? readSafe(root, "packages/lint/rules/rust.toml", readFile) : lintRulesText;
  if (!rawRules) {
    try { rawRules = fs.readFileSync(new URL("../lint/rules/rust.toml", import.meta.url), "utf8"); } catch { rawRules = null; }
  }
  let parsedRules = null;
  if (rawRules) {
    try {
      const r = parseToml(rawRules);
      if (r.version !== 1 || !r.lints?.rust || !r.lints?.clippy) problems.push("packages/lint/rules/rust.toml: must declare version = 1 with [lints.rust] and [lints.clippy]");
      else parsedRules = r;
    } catch (e) { problems.push(`packages/lint/rules/rust.toml: invalid TOML (${e.message})`); }
  } else if (hasFile("packages/lint/package.json")) {
    problems.push("packages/lint/rules/rust.toml: missing @rightkit/lint rule table");
  }

  if (parsedRules) {
    let adopting = new Set();
    const lintCfg = hasFile("rightkit-lint.json") ? readSafe(root, "rightkit-lint.json", readFile) : null;
    if (lintCfg) {
      try { const j = JSON.parse(lintCfg); if (Array.isArray(j.adopting)) adopting = new Set(j.adopting); } catch { /* json-parse handles malformed JSON */ }
    } else if (hasFile("package.json")) {
      try { const j = JSON.parse(readSafe(root, "package.json", readFile) ?? "{}"); if (Array.isArray(j?.rightkitLint?.adopting)) adopting = new Set(j.rightkitLint.adopting); } catch { /* skip */ }
    }
    const cargoManifests = normFiles.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && !SKIPPED_TREE.test(f) && !FIXTURE_TREE.test(f)).sort();
    for (const mf of cargoManifests) {
      const text = readSafe(root, mf, readFile);
      if (text === null) continue;
      let doc;
      try { doc = parseToml(text); } catch { continue; }
      const lintTable = doc?.workspace?.lints;
      if (!lintTable && !lintCfg) continue;
      if (!lintTable) continue;
      for (const [group, entries] of Object.entries(parsedRules.lints)) {
        if (!entries || typeof entries !== "object") continue;
        for (const [name, level] of Object.entries(entries)) {
          if (tier === "compile" && adopting.has(name)) continue;
          const have = lintLevel(lintTable?.[group]?.[name]);
          if (have === null || STRICTNESS[have] === undefined) {
            problems.push(`${mf}: [workspace.lints.${group}] missing @rightkit/lint entry ${name} = "${level}"`);
          } else if (STRICTNESS[have] < STRICTNESS[level]) {
            problems.push(`${mf}: [workspace.lints.${group}].${name} is "${have}", needs "${level}" per @rightkit/lint table`);
          }
        }
      }
    }
  }
  return problems;
}

/**
 * F7: Signing/notary readiness check via signing-agent health (Mac only).
 * On Dell (win32) and Linux, always returns `not-applicable` stated explicitly.
 */
export async function signingReadinessOutcome({
  platform = process.platform,
  tier = "compile",
  hasMacTarget = false,
  checkHealth = null,
} = {}) {
  if (platform !== "darwin") {
    return { status: "pass", notApplicable: true, advice: `signing/notary readiness via signing-agent health: not-applicable on ${platform}` };
  }
  if (!hasMacTarget) {
    return { status: "pass", notApplicable: true, advice: "signing/notary readiness via signing-agent health: not-applicable (no targets.mac release target)" };
  }
  if (typeof checkHealth !== "function") {
    return tier === "release"
      ? { status: "fail", code: "MAC_SIGNING_AGENT_UNCONFIGURED", detail: "signing-agent health probe is unavailable on darwin" }
      : { status: "pass", notApplicable: true, advice: "signing/notary readiness via signing-agent health: not-applicable in compile tier without signing-agent probe" };
  }
  try {
    const res = await checkHealth();
    if (res && res.ok === true) {
      if (tier === "release" && (res.hasDeveloperId === false || res.keychainOk === false || res.notaryOk === false)) {
        const why = res.detail ?? [
          res.hasDeveloperId === false ? "Developer ID identity missing" : null,
          res.keychainOk === false ? "login keychain unreadable" : null,
          res.notaryOk === false ? "notary profile unavailable" : null,
        ].filter(Boolean).join("; ");
        return { status: "fail", code: "MAC_SIGNING_AGENT_UNHEALTHY", detail: `signing/notary readiness failed: ${why}` };
      }
      return { status: "pass", advice: `signing/notary readiness: signing-agent healthy${res.pid ? ` (pid ${res.pid})` : ""}` };
    }
    const reason = res?.message ?? res?.code ?? "signing-agent returned unhealthy status";
    return tier === "release"
      ? { status: "fail", code: res?.code ?? "MAC_SIGNING_AGENT_UNHEALTHY", detail: `signing/notary readiness failed: ${reason}` }
      : { status: "pass", advice: `signing/notary readiness (compile tier, non-blocking): ${reason}` };
  } catch (error) {
    const reason = error?.message ?? String(error);
    return tier === "release"
      ? { status: "fail", code: error?.code ?? "MAC_SIGNING_AGENT_CONNECTION", detail: `signing/notary readiness failed: ${reason}` }
      : { status: "pass", advice: `signing/notary readiness (compile tier, non-blocking): ${reason}` };
  }
}

/**
 * F7 + Negative Control #6: Read-only broker admission status/capability probe.
 * Takes NO lease, acquires NO quiet lock, and admits NO compile job (D1/D2/GC-A11 preserved).
 * Refuses SSH callers that lack broker lease rights with a single Class A refusal before any compile row runs.
 */
export async function brokerAdmissionProbeOutcome({
  brokerHost = false,
  env = process.env,
  platform = process.platform,
  queryStatus = null,
} = {}) {
  if (!brokerHost) {
    return { status: "pass", notApplicable: true, advice: `broker admission probe: not-applicable (direct host on ${platform}, no broker)` };
  }
  const isSshCaller = Boolean(env?.SSH_CONNECTION || env?.SSH_CLIENT || env?.SSH_TTY);
  let reply = null;
  if (typeof queryStatus === "function") {
    try {
      reply = await queryStatus();
    } catch (error) {
      return { status: "fail", code: error?.code ?? "RK_BROKER_ADMISSION_REFUSED", detail: `broker admission probe failed (read-only status query): ${error?.message ?? String(error)}` };
    }
  }
  if (reply && (reply.ok === false || reply.status === "REJECTED" || reply.authorized === false || reply.leaseRights === false)) {
    return {
      status: "fail",
      code: reply.code ?? "RK_BROKER_ADMISSION_REFUSED",
      detail: `broker admission probe refused: ${reply.message ?? reply.reason ?? (reply.leaseRights === false ? "caller lacks broker lease rights" : "broker rejected status/capability probe")}`,
    };
  }
  const hasSshLeaseRights = reply?.leaseRights === true || reply?.sshCallerAllowed === true || reply?.capabilities?.sshCaller === true || reply?.capabilities?.leaseRights === true;
  if (isSshCaller && !hasSshLeaseRights) {
    return {
      status: "fail",
      code: "RK_BROKER_ADMISSION_REFUSED",
      detail: "broker admission probe refused: ssh caller has no lease rights on this broker (zero compile rows allowed)",
    };
  }
  if (reply && reply.ok === true) {
    return { status: "pass", advice: `broker admission probe: read-only status/capability OK${reply.dataRoot ? ` (${reply.dataRoot})` : ""} [no lease taken]` };
  }
  return { status: "fail", code: "RK_BROKER_UNAVAILABLE", detail: "broker admission probe: broker control endpoint returned no capability/status answer" };
}

/**
 * Class A qualify readiness #5: when running on macOS over SSH/non-Aqua and `rightkit-qa.toml` declares
 * `[[snapshot.credentials]]`, verify an Aqua GUI session exists and the signing agent's `probe` confirms `keychainOk`.
 */
export async function qaKeychainSshReadinessOutcome({
  platform = process.platform,
  env = process.env,
  files = [],
  root = process.cwd(),
  readFile = (f) => fs.readFileSync(f, "utf8"),
  detectSession = null,
  probeAgent = null,
  requireGui = null,
} = {}) {
  if (platform !== "darwin") {
    return { status: "pass", notApplicable: true, advice: `QA keychain SSH readiness: not-applicable on ${platform}` };
  }
  const qaConfigs = files.map(normPath).filter((f) => /(^|\/)rightkit-qa\.toml$/.test(f) && !SKIPPED_TREE.test(f) && !FIXTURE_TREE.test(f) && !TEST_FILE.test(f));
  let needsCredentials = false;
  for (const cfg of qaConfigs) {
    const raw = readSafe(root, cfg, readFile);
    if (raw === null) continue;
    try {
      const doc = parseToml(raw.replace(/^\uFEFF/, ""));
      if (Array.isArray(doc?.snapshot?.credentials) && doc.snapshot.credentials.length > 0) {
        needsCredentials = true;
        break;
      }
    } catch { /* broken TOML handled elsewhere */ }
  }
  if (!needsCredentials) {
    return { status: "pass", notApplicable: true, advice: "QA keychain SSH readiness: not-applicable (no [[snapshot.credentials]] declared)" };
  }
  let session;
  try {
    session = typeof detectSession === "function"
      ? detectSession({ env })
      : { guiRunner: Boolean(env?.SSH_CONNECTION || env?.SSH_CLIENT || env?.SSH_TTY) };
  } catch (error) {
    session = { guiRunner: Boolean(env?.SSH_CONNECTION || env?.SSH_CLIENT || env?.SSH_TTY), reason: error?.message ?? "unknown session" };
  }
  if (!session?.guiRunner) {
    return { status: "pass", notApplicable: true, advice: "QA keychain SSH readiness: running in interactive Aqua session" };
  }
  if (typeof requireGui === "function") {
    try {
      requireGui();
    } catch (error) {
      return { status: "fail", code: error?.code ?? "MAC_SIGNING_NO_GUI_SESSION", detail: `Mac QA over SSH requires an active logged-in Aqua GUI session: ${error?.message ?? String(error)}` };
    }
  }
  if (typeof probeAgent !== "function") {
    return {
      status: "fail",
      code: "MAC_SIGNING_AGENT_UNCONFIGURED",
      detail: "Mac QA over SSH keychain probe is unavailable (no Aqua signing-agent probe supplied)",
    };
  }
  try {
    const probe = await probeAgent();
    if (probe && probe.ok === true && probe.keychainOk === true) {
      return { status: "pass", advice: "QA keychain SSH readiness: Aqua GUI session active & keychain readable" };
    }
    return {
      status: "fail",
      code: "MAC_QA_KEYCHAIN_UNREADABLE",
      detail: `Mac QA over SSH cannot read Aqua login keychain (${probe?.detail ?? probe?.message ?? "keychainOk=false"})`,
    };
  } catch (error) {
    return {
      status: "fail",
      code: error?.code ?? "MAC_SIGNING_AGENT_UNAVAILABLE",
      detail: `Mac QA over SSH keychain probe failed (${error?.message ?? String(error)})`,
    };
  }
}

const normalizeProcName = (name, platform) => {
  const base = String(name ?? "").trim().replace(/^"+|"+$/g, "");
  return platform === "win32" ? base.replace(/\.exe$/i, "").toLowerCase() : path.posix.basename(base);
};

/**
 * Class A qualify readiness #6: check `[snapshot].process_names` in `rightkit-qa.toml` against live processes
 * before compiling or launching QA so an already-running target app fails in seconds rather than after packaging.
 */
export function qaAppAlreadyRunningProblems({
  platform = process.platform,
  files = [],
  root = process.cwd(),
  readFile = (f) => fs.readFileSync(f, "utf8"),
  spawnSync = backgroundSpawnSync,
} = {}) {
  const qaConfigs = files.map(normPath).filter((f) => /(^|\/)rightkit-qa\.toml$/.test(f) && !SKIPPED_TREE.test(f) && !FIXTURE_TREE.test(f) && !TEST_FILE.test(f));
  const wanted = [];
  for (const cfg of qaConfigs) {
    const raw = readSafe(root, cfg, readFile);
    if (raw === null) continue;
    try {
      const doc = parseToml(raw.replace(/^\uFEFF/, ""));
      const names = Array.isArray(doc?.snapshot?.process_names) ? doc.snapshot.process_names : [];
      for (const name of names) {
        if (typeof name === "string" && name.trim()) wanted.push({ cfg, name: name.trim(), key: normalizeProcName(name, platform) });
      }
    } catch { /* invalid TOML handled elsewhere */ }
  }
  if (!wanted.length) return [];
  const res = platform === "win32"
    ? spawnSync("tasklist", ["/FO", "CSV", "/NH"], { encoding: "utf8", windowsHide: true, timeout: 10000 })
    : spawnSync("ps", ["-axo", "comm="], { encoding: "utf8", windowsHide: true, timeout: 10000 });
  if (!res || res.error || res.status !== 0) return [];
  const running = new Set();
  for (const line of String(res.stdout ?? "").split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    if (platform === "win32") {
      if (trimmed.startsWith("INFO:")) continue;
      const first = trimmed.split(",")[0];
      const norm = normalizeProcName(first, platform);
      if (norm) running.add(norm);
    } else {
      const norm = normalizeProcName(trimmed, platform);
      if (norm) running.add(norm);
    }
  }
  const problems = [];
  const reported = new Set();
  for (const item of wanted) {
    if (!running.has(item.key)) continue;
    const dedup = `${item.cfg}|${item.key}`;
    if (reported.has(dedup)) continue;
    reported.add(dedup);
    problems.push(`${item.cfg}: target app process "${item.name}" is already running on this host; close it before running qualify/QA`);
  }
  return problems;
}

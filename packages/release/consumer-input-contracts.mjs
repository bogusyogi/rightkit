import { spawnSync } from "./background-process.mjs";
import fs from "node:fs";
import path from "node:path";
import { parseYaml } from "./workflow-yaml.mjs";
import { readBytes as keptBytes } from "./run-files.mjs";

const readText = (root, rel) => keptBytes(root, rel)?.toString("utf8").replace(/^\uFEFF/, "") ?? null;
const WORKFLOW = /^\.github\/workflows\/[^/]+\.ya?ml$/;
const CHECKOUT = /^actions\/checkout@/;

const asList = (value) => (Array.isArray(value) ? value : value === undefined || value === null || value === "" ? [] : [value]);
const lines = (value) => (typeof value === "string" ? value.split("\n").map((l) => l.trim()).filter(Boolean) : asList(value).map(String));

function workflows(root, files) {
  return files.filter((f) => WORKFLOW.test(f)).sort().map((file) => {
    const text = readText(root, file);
    if (text === null) return { file, error: "unreadable", text: "" };
    try { return { file, doc: parseYaml(text), text }; } catch (error) { return { file, error: error.message, text }; }
  });
}

function selfCheckout(job) {
  const steps = Array.isArray(job?.steps) ? job.steps : [];
  const found = [];
  steps.forEach((step, index) => {
    if (!step || typeof step !== "object" || typeof step.uses !== "string" || !CHECKOUT.test(step.uses)) return;
    const w = step.with && typeof step.with === "object" ? step.with : {};
    if (w.repository && !/^\$\{\{\s*github\.repository\s*\}\}$/.test(String(w.repository))) return;
    const sparse = w["sparse-checkout"] === undefined ? null : lines(w["sparse-checkout"]).map((d) => d.replace(/^\/+|\/+$/g, ""));
    found.push({ index, step, path: typeof w.path === "string" ? w.path.replace(/^\.\/|\/+$/g, "") : "", sparse, cone: String(w["sparse-checkout-cone-mode"] ?? "true") !== "false" });
  });
  return found.length === 1 ? found[0] : null;
}

function runnerLabels(job) {
  const matrix = job?.strategy?.matrix && typeof job.strategy.matrix === "object" ? job.strategy.matrix : {};
  const expand = (label) => {
    const m = /^\$\{\{\s*matrix\.([A-Za-z0-9_-]+)\s*\}\}$/.exec(String(label).trim());
    if (!m) return [String(label)];
    const values = asList(matrix[m[1]]).map(String);
    for (const entry of asList(matrix.include)) if (entry && typeof entry === "object" && entry[m[1]] !== undefined) values.push(String(entry[m[1]]));
    return values.length ? values : [String(label)];
  };
  const runsOn = job?.["runs-on"];
  if (runsOn && typeof runsOn === "object" && !Array.isArray(runsOn)) return asList(runsOn.labels).flatMap(expand);
  return asList(runsOn).flatMap(expand);
}

export function coneIncludesFile(dirs, file) {
  const parent = path.posix.dirname(file);
  if (parent === ".") return true;
  return dirs.some((d) => file.startsWith(`${d}/`) || d === parent || d.startsWith(`${parent}/`));
}
const coneIncludesDir = (dirs, dir) => dirs.some((d) => dir === d || dir.startsWith(`${d}/`) || d.startsWith(`${dir}/`));

const WORKSPACE_PREFIX = /^(?:\$\{\{\s*github\.workspace\s*\}\}|\$\{?GITHUB_WORKSPACE\}?|\$env:GITHUB_WORKSPACE|%GITHUB_WORKSPACE%)[\\/]+/i;
const PATH_TOKEN = /[A-Za-z0-9_.@${}:%-][A-Za-z0-9_.@${}:%\\/-]*[\\/][A-Za-z0-9_.@\\/-]*[A-Za-z0-9_-]/g;
const SCRIPT_COMMENT = /^\s*(?:#|REM\b|::)/i;
const GIT_COMMAND = /^\s*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*(?:if\s+!?\s*)?git\s/;

export function scriptPaths(script) {
  const out = new Set();
  for (const line of String(script ?? "").split("\n")) {
    if (SCRIPT_COMMENT.test(line) || GIT_COMMAND.test(line)) continue;
    const pieces = [...line.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
    for (const piece of pieces) {
      if (/[*?]/.test(piece)) continue;
      for (const raw of piece.match(PATH_TOKEN) ?? []) {
        const token = raw.trim().replace(WORKSPACE_PREFIX, "").replace(/\\+/g, "/").replace(/^\.\//, "").replace(/\/+$/, "");
        if (!token || token.startsWith("/") || token.startsWith("../") || /[${}%]|\s/.test(token)) continue;
        out.add(token);
      }
    }
  }
  return [...out];
}

function checkoutStepInput({ root, files }) {
  const out = [];
  const tracked = new Set(files);
  const trackedDirs = new Set();
  for (const f of files) for (let d = path.posix.dirname(f); d !== "."; d = path.posix.dirname(d)) trackedDirs.add(d);
  for (const wf of workflows(root, files)) {
    if (wf.error) {
      if (/sparse-checkout\s*:/.test(wf.text)) out.push({ file: wf.file, subject: "parse", problem: `${wf.file} uses a sparse checkout but cannot be read by the strict workflow parser (${wf.error}), so its step inputs cannot be checked`, fix: "write the workflow in the YAML subset packages/release/workflow-yaml.mjs reads" });
      continue;
    }
    for (const [jobId, job] of Object.entries(wf.doc?.jobs ?? {})) {
      const checkout = selfCheckout(job);
      if (!checkout || checkout.sparse === null || !checkout.cone || checkout.sparse.length === 0) continue;
      const base = checkout.path;
      const relative = (p) => (base && p.startsWith(`${base}/`) ? p.slice(base.length + 1) : base ? null : p);
      const missing = new Map();
      job.steps.slice(checkout.index + 1).forEach((step, i) => {
        if (!step || typeof step !== "object") return;
        const name = String(step.name ?? step.uses ?? `step ${checkout.index + 2 + i}`);
        const candidates = [];
        const wd = step["working-directory"] ?? job.defaults?.run?.["working-directory"];
        if (typeof wd === "string" && step.run !== undefined) candidates.push(wd.replace(WORKSPACE_PREFIX, "").replace(/\\+/g, "/").replace(/^\.\/|\/+$/g, ""));
        if (typeof step.run === "string") candidates.push(...scriptPaths(step.run));
        for (const candidate of candidates) {
          const rel = relative(candidate);
          if (rel === null || rel === "" || rel === ".") continue;
          const isFile = tracked.has(rel);
          const isDir = !isFile && trackedDirs.has(rel);
          if (!isFile && !isDir) continue;
          const present = isFile ? coneIncludesFile(checkout.sparse, rel) : coneIncludesDir(checkout.sparse, rel);
          if (!present && !missing.has(rel)) missing.set(rel, name);
        }
      });
      for (const [rel, stepName] of missing) {
        out.push({
          file: wf.file, subject: `${jobId}:${rel}`,
          problem: `${wf.file} job ${jobId}: step "${stepName}" reads ${rel}, which its sparse checkout (${checkout.sparse.join(", ")}) does not materialize`,
          fix: `add ${path.posix.dirname(rel) === "." ? rel : tracked.has(rel) ? path.posix.dirname(rel) : rel} to the job's sparse-checkout list, or stop reading it`,
        });
      }
    }
  }
  return out;
}

export const WIN_MAX_FILE = 259;
export const WIN_MAX_DIR = 247;
const HOSTED_WINDOWS = /^windows-(?:latest|\d{4}|11-arm|\d+[a-z0-9-]*)$/i;
const gitBool = (value) => (/^(?:true|1|yes|on)$/i.test(String(value).trim()) ? true : /^(?:false|0|no|off)$/i.test(String(value).trim()) ? false : "unknown");
const SET_LINE = /^git\s+config\s+(--system|--global)\s+(?:--bool\s+)?(?:--(?:add|replace-all)\s+)?core\.longpaths\s+([A-Za-z0-9]+)\s*;?$/i;
const NEUTRAL_LINE = /^(?:$|#|set\s+-[euxo]+(?:\s+pipefail)?\s*$|\$ErrorActionPreference\s*=\s*['"]Stop['"]\s*;?$)/i;
const STANDARD_SHELLS = new Set(["bash", "pwsh", "powershell", "sh", "cmd"]);
const MENTIONS_LONGPATHS = /core\.longpaths/i;

export function envLongpaths(env) {
  if (!env || typeof env !== "object") return null;
  const values = Object.entries(env).filter(([k]) => /^GIT_CONFIG_(?:COUNT|KEY_\d+|VALUE_\d+)$/.test(k));
  if (values.some(([, v]) => /\$\{\{/.test(String(v)))) return "unknown";
  if (env.GIT_CONFIG_COUNT === undefined) return null;
  const count = String(env.GIT_CONFIG_COUNT).trim();
  if (count === "" || count === "0") return null;
  if (!/^[1-9]\d*$/.test(count)) return "unknown";
  for (let i = 0; i < Number(count); i += 1) if (env[`GIT_CONFIG_KEY_${i}`] === undefined || env[`GIT_CONFIG_VALUE_${i}`] === undefined) return "error";
  let value = null;
  for (let i = 0; i < Number(count); i += 1) {
    if (String(env[`GIT_CONFIG_KEY_${i}`] ?? "").trim().toLowerCase() === "core.longpaths") value = gitBool(env[`GIT_CONFIG_VALUE_${i}`] ?? "");
  }
  return value;
}

function alwaysRuns(condition) {
  if (condition === undefined) return true;
  const text = String(condition).trim().replace(/^\$\{\{\s*([\s\S]*?)\s*\}\}$/, "$1").trim();
  if (/^(?:true|always\(\)|success\(\))$/.test(text)) return true;
  if (/^runner\.os\s*==\s*['"]Windows['"]$/.test(text)) return true;
  return false;
}

function judgeStep(step) {
  if (!step || typeof step !== "object") return "none";
  if (typeof step.uses === "string") return MENTIONS_LONGPATHS.test(JSON.stringify(step)) ? "unsupported" : "none";
  if (typeof step.run !== "string" || !MENTIONS_LONGPATHS.test(step.run)) return "none";
  const shell = step.shell === undefined ? "bash" : String(step.shell).trim();
  if (!alwaysRuns(step.if) || !STANDARD_SHELLS.has(shell) || step["continue-on-error"] !== undefined) return "unsupported";
  const sets = {};
  for (const line of step.run.split("\n").map((l) => l.trim())) {
    if (NEUTRAL_LINE.test(line)) continue;
    const m = SET_LINE.exec(line);
    if (!m) return "unsupported";
    const value = gitBool(m[2]);
    if (value === "unknown") return "unsupported";
    sets[m[1].slice(2).toLowerCase()] = value;
  }
  return Object.keys(sets).length ? sets : "unsupported";
}

export function effectiveLongpaths(steps, env) {
  const files = { system: null, global: null };
  let unknown = false;
  for (const step of steps) {
    const judged = judgeStep(step);
    if (judged === "unsupported") unknown = true;
    else if (judged !== "none") Object.assign(files, judged);
  }
  const fromEnv = envLongpaths(env);
  if (fromEnv === "unknown" || fromEnv === "error") return fromEnv;
  if (fromEnv !== null) return fromEnv;
  if (unknown) return "unknown";
  return files.global ?? files.system ?? false;
}

export const windowsWorkspace = (name, checkoutPath = "") => `D:\\a\\${name}\\${name}\\${checkoutPath ? `${checkoutPath.replace(/\//g, "\\")}\\` : ""}`;

export function repositoryName(repo) {
  if (!repo) return null;
  const r = spawnSync("git", ["-C", String(repo), "config", "--get", "remote.origin.url"], { encoding: "utf8", windowsHide: true });
  const m = /github\.com[:/]+[^/\s]+\/([^/\s]+?)(?:\.git)?\/?$/i.exec(String(r.stdout ?? "").trim());
  if (r.status === 0 && m) return m[1];
  // The RustRight gate checks a copy of the commit with no remote; its step list names the repository instead
  // (gate/scan-steps.mjs writes `scan --repository=<name>` from the checkout's origin, and `scan` sets this).
  const named = process.env.RK_REPOSITORY_NAME;
  return typeof named === "string" && /^[A-Za-z0-9_.-]+$/.test(named) ? named : null;
}

export function overLongPaths(files, prefix, sparse = null) {
  const kept = sparse ? files.filter((f) => coneIncludesFile(sparse, f)) : files;
  const tooLong = [];
  const dirs = new Set();
  for (const f of kept) {
    if (prefix.length + f.length > WIN_MAX_FILE) tooLong.push(f);
    for (let d = path.posix.dirname(f); d !== "."; d = path.posix.dirname(d)) if (prefix.length + d.length > WIN_MAX_DIR) dirs.add(d);
  }
  const longest = [...tooLong, ...dirs].sort((a, b) => b.length - a.length || (a < b ? -1 : 1))[0] ?? null;
  return { files: tooLong, dirs: [...dirs], longest };
}

function checkoutLongpaths({ root, files, repo, repositoryName: given }) {
  const out = [];
  const name = given !== undefined ? given : repositoryName(repo);
  for (const wf of workflows(root, files)) {
    if (wf.error) {
      if (/windows/i.test(wf.text) && /actions\/checkout@/.test(wf.text)) out.push({ file: wf.file, subject: "parse", problem: `UNSUPPORTED: ${wf.file} checks out on a Windows runner but cannot be read by the strict workflow parser (${wf.error}), so its long-path capability cannot be checked`, fix: "write the workflow in the YAML subset packages/release/workflow-yaml.mjs reads" });
      continue;
    }
    for (const [jobId, job] of Object.entries(wf.doc?.jobs ?? {})) {
      const labels = runnerLabels(job);
      if (labels.some((l) => /^self-hosted$/i.test(l))) continue;
      const windows = labels.filter((l) => HOSTED_WINDOWS.test(l.trim()));
      if (!windows.length) continue;
      const checkout = selfCheckout(job);
      if (!checkout || (checkout.sparse !== null && !checkout.cone)) continue;
      const prefix = windowsWorkspace(name ?? "x", checkout.path);
      const long = overLongPaths(files, prefix, checkout.sparse);
      const unknownWide = name ? null : overLongPaths(files, windowsWorkspace("x".repeat(100), checkout.path), checkout.sparse);
      if (!long.longest && !unknownWide?.longest) continue;
      const env = { ...(wf.doc.env ?? {}), ...(job.env ?? {}), ...(checkout.step.env ?? {}) };
      const effective = effectiveLongpaths(job.steps.slice(0, checkout.index), env);
      if (effective === true) continue;
      const unsupported = effective === "unknown";
      if (effective === "error") {
        out.push({ file: wf.file, subject: jobId, problem: `${wf.file} job ${jobId} (${windows.join(", ")}) sets GIT_CONFIG_COUNT with a pair below it missing its GIT_CONFIG_KEY_n or GIT_CONFIG_VALUE_n: git refuses to run, so the checkout of ${long.longest ? long.files.length : unknownWide.files.length} over-long tracked path(s) has no Git long paths`, fix: "give every index below GIT_CONFIG_COUNT both a GIT_CONFIG_KEY_n and a GIT_CONFIG_VALUE_n, or lower the count" });
        continue;
      }
      const after = job.steps.slice(checkout.index + 1).some((s) => s && typeof s.run === "string" && MENTIONS_LONGPATHS.test(s.run));
      if (!long.longest) {
        out.push({ file: wf.file, subject: jobId, problem: `UNSUPPORTED: ${wf.file} job ${jobId} (${windows.join(", ")}) checks out ${unknownWide.files.length} tracked path(s) that exceed the Win32 limit under D:\\a\\<repo>\\<repo>\\ for a long enough repository name, and the repository name is unknown (no GitHub remote origin), without proven Git long paths`, fix: "enable core.longpaths before the checkout, or check a clone whose origin names the GitHub repository" });
        continue;
      }
      out.push({
        file: wf.file, subject: jobId,
        problem: `${unsupported ? "UNSUPPORTED: " : ""}${wf.file} job ${jobId} (${windows.join(", ")}) checks out ${long.files.length} tracked file path(s) longer than ${WIN_MAX_FILE} characters under ${prefix}${name ? "" : " (repository name unknown; shortest possible)"} (longest: ${prefix.length + long.longest.length} characters, ${long.longest}) without ${unsupported ? "provable " : ""}Git long paths${unsupported ? " (a step or environment before the checkout touches core.longpaths in a way this check cannot prove runs: a condition, echo or other shell text, a custom shell, an action, an expression, or a GIT_CONFIG_COUNT git would refuse)" : ""}${after ? " (core.longpaths is enabled only after the checkout)" : ""}: git fails with "Filename too long"`,
        fix: "add an unconditional step before the checkout whose whole script is `git config --system core.longpaths true`, or leave the long paths out of the job's sparse checkout",
      });
    }
  }
  return out;
}

export const SOURCE_RELATIONS = Object.freeze([
  Object.freeze({
    id: "proven-controls-status-row",
    source: "factory/tools/proven-controls/hand-entries.json",
    select: "[*].statusDocBlock",
    target: "docs/sr1-status.md",
    adapter: "markdown-table-first-cell",
    about: "SwiftRight: each hand entry's statusDocBlock names a row of docs/sr1-status.md (factory/tools/proven-controls/generate.py status_doc_rows)",
  }),
]);
export const APP_RELATIONS_FILE = ".rightkit/source-relations.json";
const ADAPTERS = new Set(["markdown-table-first-cell"]);

export function selectValues(doc, select) {
  const steps = String(select).match(/\[\*\]|[^.[\]]+/g) ?? [];
  let current = [{ at: "", value: doc }];
  for (const step of steps) {
    const next = [];
    for (const { at, value } of current) {
      if (step === "[*]") { if (Array.isArray(value)) value.forEach((v, i) => next.push({ at: `${at}[${i}]`, value: v })); else next.push({ at: `${at}[*]`, value: undefined }); }
      else next.push({ at: at ? `${at}.${step}` : step, value: value && typeof value === "object" && !Array.isArray(value) ? value[step] : undefined });
    }
    current = next;
  }
  return current;
}

export function markdownFirstCells(text) {
  const ids = new Set();
  for (const line of String(text).replace(/\r\n/g, "\n").split("\n---\n")[0].split("\n")) {
    if (!line.startsWith("|")) continue;
    const cell = line.trim().replace(/^\|+|\|+$/g, "").split("|")[0].trim();
    const m = /^([A-Za-z0-9][\w.-]*)\s/.exec(`${cell} `);
    if (m) ids.add(m[1]);
  }
  return ids;
}

function relationsOf(root, files) {
  const relations = SOURCE_RELATIONS.map((r) => ({ ...r, origin: "RightKit" }));
  const problems = [];
  if (files.includes(APP_RELATIONS_FILE)) {
    let doc = null;
    try { doc = JSON.parse(readText(root, APP_RELATIONS_FILE) ?? ""); } catch (error) { problems.push(`${APP_RELATIONS_FILE} is not JSON: ${error.message}`); }
    if (doc) {
      if (doc.schema !== 1 || !Array.isArray(doc.relations)) problems.push(`${APP_RELATIONS_FILE} is not { "schema": 1, "relations": [...] }`);
      else doc.relations.forEach((r, i) => {
        const ok = r && typeof r === "object" && ["id", "source", "select", "target", "adapter"].every((k) => typeof r[k] === "string" && r[k]);
        if (!ok) problems.push(`${APP_RELATIONS_FILE} relations[${i}] needs id, source, select, target and adapter strings`);
        else if (!ADAPTERS.has(r.adapter)) problems.push(`${APP_RELATIONS_FILE} relations[${i}] adapter "${r.adapter}" is not one of ${[...ADAPTERS].join(", ")}`);
        else relations.push({ ...r, origin: APP_RELATIONS_FILE });
      });
    }
  }
  return { relations, problems };
}

function sourceRelation({ root, files }) {
  const out = [];
  const { relations, problems } = relationsOf(root, files);
  for (const problem of problems) out.push({ file: APP_RELATIONS_FILE, subject: "declaration", problem, fix: "fix the declaration" });
  const present = new Set(files);
  for (const rel of relations) {
    if (!present.has(rel.source)) continue;
    let doc;
    try { doc = JSON.parse(readText(root, rel.source) ?? ""); } catch (error) {
      out.push({ file: rel.source, subject: `${rel.id}:parse`, problem: `${rel.source} is not JSON (${error.message}), so its ${rel.select} references to ${rel.target} cannot be checked`, fix: "commit valid JSON" });
      continue;
    }
    const text = present.has(rel.target) ? readText(root, rel.target) : null;
    if (text === null) {
      out.push({ file: rel.source, subject: `${rel.id}:target`, problem: `${rel.source} references rows of ${rel.target} (${rel.id}), which is not in the tree`, fix: `commit ${rel.target} or remove the references` });
      continue;
    }
    const rows = markdownFirstCells(text);
    for (const { at, value } of selectValues(doc, rel.select)) {
      if (typeof value !== "string" || !value) {
        out.push({ file: rel.source, subject: `${rel.id}:${at}`, problem: `${rel.source} ${at} is ${value === undefined ? "missing" : JSON.stringify(value)}; it must name a row of ${rel.target}`, fix: `set it to the id in the first cell of a ${rel.target} table row` });
      } else if (!rows.has(value)) {
        out.push({ file: rel.source, subject: `${rel.id}:${value}`, problem: `${rel.source} ${at} names row "${value}", which ${rel.target} does not have (${rows.size} table row id(s) before its first --- line${rows.size === 0 ? "; a document escaped into one line has none" : ""})`, fix: `restore the "${value}" row in ${rel.target}, or point ${at} at a row that exists` });
      }
    }
  }
  return out;
}

export const CONSUMER_INPUT_RULES = Object.freeze([
  { id: "checkout-step-input", gap: "CA-07", run: checkoutStepInput },
  { id: "source-relation", gap: "CA-09", run: sourceRelation },
  { id: "checkout-longpaths", gap: "CA-11", run: checkoutLongpaths },
]);

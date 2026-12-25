import { EN_RULES, scanSnapshotEnforcement } from "./enforcement.mjs";
import { validateSidecarManifest } from "./stage-sidecar.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { LEGION_SEMANTIC_RULES } from "./legion-semantic-contracts.mjs";
import { CONSUMER_INPUT_RULES } from "./consumer-input-contracts.mjs";
import { CONSUMER_CONTRACT_RULES } from "./consumer-contracts.mjs";
import { OWNERSHIP_CLASS_RULES } from "./ownership-class-rules.mjs";
import { SOURCE_CLOSURE_RULES } from "./source-closure-rules.mjs";
import { SHELL_CONTRACT_RULES } from "./shell-contract.mjs";
import { neutralIgnored } from "./stage-ledger.mjs";
import { waiverKindOf, waiversIn } from "./lint-waivers.mjs";
import { CONSUMER_SOURCE_RULES } from "./consumer-source-contracts.mjs";
import { CONSUMER_POLICY_RULES } from "./consumer-policy.mjs";
import { engineRecordStore, suiteKeyLiteral, suiteUpdaterKey } from "./suite-trust-roots.mjs";
import { readBytes, withKeptReads } from "./run-files.mjs";
import { EARLY_CHECK_RULES } from "./early-checks.mjs";
import { guardVerdict } from "./guard-verdict.mjs";
import { sourceSwitchFindings } from "./release-switch-scan.mjs";
import { scanCargoProfileContract } from "./cargo-profile-contract.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
// RightKit's own repository is the one whose packages/release/package.json is named @rightkit/release; a few rules skip it
// (moved here from broker-exception.mjs, which went with the old gate: bogusyogi/orthic#36 RK-02).
const RIGHTKIT_IDENTITY_FILE = "packages/release/package.json";
const RIGHTKIT_IDENTITY_NAME = "@rightkit/release";
const isRightKitIdentity = (packageJsonText) => {
  try { return JSON.parse(String(packageJsonText))?.name === RIGHTKIT_IDENTITY_NAME; } catch { return false; }
};
export const readText = (root, rel) => readBytes(root, rel)?.toString("utf8") ?? null;
export const readJson = (root, rel) => { const text = readText(root, rel); try { return text === null ? null : JSON.parse(text); } catch { return null; } };

const GIT_LOCATION = /^GIT_(?:DIR|WORK_TREE|INDEX_FILE|COMMON_DIR|PREFIX|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|NAMESPACE)$/i;
const gitEnv = (extra = {}) => ({ ...Object.fromEntries(Object.entries(process.env).filter(([key]) => !GIT_LOCATION.test(key))), ...extra });

function git(args, { cwd, input, env = gitEnv(), encoding = "utf8", maxBuffer = 512 * 1024 * 1024 } = {}) {
  const r = spawnSync("git", args, { cwd, input, env, encoding, maxBuffer });
  if (r.error || r.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${r.error?.message ?? String(r.stderr).trim()}`);
  return r.stdout;
}

/** `<rev>:<path>` objects in two git processes however many there are (a process per file cost minutes on Windows). Returns
 * Map(spec -> { type, bytes }) with the raw object bytes; a spec git does not resolve has no entry. Sizes are asked first, so each
 * content batch fits its buffer. A spec a batch line cannot carry, or that git resolves against the working folder (`rev:./x`,
 * where `rev:../x` ends the whole batch), is read on its own. */
export function readObjects(repo, specs, { batchBytes = BATCH_BYTES } = {}) {
  const out = new Map();
  const listed = [];
  for (const spec of new Set(specs)) {
    if (!/\n|\r$|:\.\.?[\/\\]/.test(spec)) { listed.push(spec); continue; }
    try {
      const type = git(["cat-file", "-t", spec], { cwd: repo }).trim();
      out.set(spec, { type, bytes: git(["cat-file", type, spec], { cwd: repo, encoding: null }) });
    } catch { /* not resolved */ }
  }
  if (!listed.length) return out;
  const answers = git(["cat-file", "--batch-check"], { cwd: repo, input: `${listed.join("\n")}\n` }).split("\n");
  if (answers.length !== listed.length + 1) throw new Error(`git cat-file --batch-check answered ${answers.length - 1} of ${listed.length} names`);
  const objects = new Map();
  const found = [];
  listed.forEach((spec, i) => {
    const m = /^([0-9a-f]{40,64}) (blob|tree|commit|tag) (\d+)$/.exec(answers[i]);
    if (!m) return;
    found.push([spec, m[1]]);
    objects.set(m[1], { type: m[2], size: Number(m[3]) });
  });
  const oids = [...objects.keys()];
  for (let from = 0; from < oids.length;) {
    let to = from, bytes = 0;
    while (to < oids.length && (to === from || bytes + objects.get(oids[to]).size <= batchBytes)) bytes += objects.get(oids[to++]).size;
    const batch = oids.slice(from, to);
    from = to;
    const raw = git(["cat-file", "--batch"], { cwd: repo, input: `${batch.join("\n")}\n`, encoding: null, maxBuffer: bytes + batch.length * 128 + 1024 * 1024 });
    let at = 0;
    for (const oid of batch) {
      const object = objects.get(oid);
      const eol = raw.indexOf(10, at);
      const header = eol < 0 ? "" : raw.toString("latin1", at, eol);
      if (header !== `${oid} ${object.type} ${object.size}`) throw new Error(`git cat-file did not return object ${oid}: ${JSON.stringify(header.slice(0, 120))}`);
      object.bytes = raw.subarray(eol + 1, eol + 1 + object.size);
      at = eol + 2 + object.size;
    }
  }
  for (const [spec, oid] of found) out.set(spec, objects.get(oid));
  return out;
}
const gitLookups = new Map();
function gitLookup(args, { cwd }) {
  const key = JSON.stringify([cwd, args]);
  if (!gitLookups.has(key)) { try { gitLookups.set(key, { out: git(args, { cwd }) }); } catch (error) { gitLookups.set(key, { error }); } }
  const hit = gitLookups.get(key);
  if (hit.error) throw hit.error;
  return hit.out;
}

export function repoRoot(dir) {
  const r = spawnSync("git", ["rev-parse", "--show-toplevel"], { cwd: dir, env: gitEnv(), encoding: "utf8" });
  return r.error || r.status !== 0 || !String(r.stdout).trim() ? null : path.resolve(String(r.stdout).trim());
}

function eolPolicy({ root, commit, repo = process.cwd() }) {
  const grep = spawnSync("git", ["grep", "-z", "-l", "-I", "-e", "\r", commit, "--"], { cwd: repo, env: gitEnv(), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (grep.error) throw new Error(`git grep failed: ${grep.error.message}`);
  if (grep.stderr.trim()) throw new Error(`git grep failed: ${grep.stderr.trim()}`);
  if (grep.status === 1) return [];
  if (grep.status !== 0) throw new Error(`git grep failed with status ${grep.status}`);
  const files = grep.stdout.split("\0").filter(Boolean).map((f) => f.slice(commit.length + 1));
  const attrs = git(["--work-tree", root, "check-attr", "-z", "--stdin", "text", "eol"], { cwd: repo, input: files.join("\0") }).split("\0");
  const seen = new Map();
  for (let i = 0; i + 2 < attrs.length; i += 3) seen.set(attrs[i], { ...seen.get(attrs[i]), [attrs[i + 1]]: attrs[i + 2] });
  const eligible = [...seen].filter(([, a]) => a.eol === "lf" && a.text !== "unset").map(([file]) => file);
  const bad = eligible.filter((file) => git(["cat-file", "blob", `${commit}:${file}`], { cwd: repo, encoding: null }).includes(Buffer.from("\r\n")));
  return bad.length ? [{
    problem: `${bad.length} file(s) committed with CRLF although .gitattributes says eol=lf (a fresh checkout shows them modified; hashed and byte-compared copies differ on Windows): ${bad.join(", ")}`,
    fix: `git add --renormalize -- ${bad.join(" ")} && git commit`,
  }] : [];
}

const ALIAS_SUBCOMMANDS = "cargo|rustc|rustdoc|run|build|owns|status|attach|cancel|list|quiet|queue|prune|deps|profiles|forecast-report|resume-admission|pause-admission|remote|cutover|storage|verify-receipt";
const ALIAS_FORMS = [
  [new RegExp(`(^|[^-./@A-Za-z0-9_$])rightkit(?= (?:${ALIAS_SUBCOMMANDS})(?![-\\w]))`, "gm"), "$1rustright"],
  [new RegExp(`([\\[(]\\s*)(["'\`])rightkit\\2(?=\\s*,\\s*(?:\\/\\/[^\\n]*\\n\\s*)*(?:\\[\\s*)?["'\`](?:${ALIAS_SUBCOMMANDS})["'\`])`, "g"), "$1$2rustright$2"],
  [new RegExp(`([\\[(]\\s*)\\\\(["'])rightkit\\\\\\2(?=\\s*,\\s*\\\\["'](?:${ALIAS_SUBCOMMANDS})\\\\["'])`, "g"), "$1\\$2rustright\\$2"],
  [new RegExp(`([\\[(]\\s*)(["'])rightkit\\2(\\.(?:into|to_string|to_owned)\\(\\))(?=\\s*,\\s*["'](?:${ALIAS_SUBCOMMANDS})["'])`, "g"), "$1$2rustright$2$3"],
  [/\b(run|spawn|spawnSync|execFile|execFileSync|execa|resolveCommand|which|Command::new)\((["'])rightkit\2/g, "$1($2rustright$2"],
  [/(["'])rightkit\.(cmd|exe)\1/g, "$1rustright.$2$1"],
  [new RegExp(`(^|[^-./@A-Za-z0-9_$])rightkit\\.(cmd|exe)(?= (?:${ALIAS_SUBCOMMANDS})(?![-\\w]))`, "gm"), "$1rustright.$2"],
  [/(["'])rustright\.cmd\1(\s*:\s*)(["'])rightkit\3/g, "$1rustright.cmd$1$2$3rustright$3"],
  [/\bcmd:(\s*)(["'])rightkit\2/g, "cmd:$1$2rustright$2"],
  [/\b(command|cmd|program|bin|binary|exe|executable|tool|base|first|client|argv0)(\s*(?:===?|!==?)\s*)(["'])rightkit\3/g, "$1$2$3rustright$3", { unlessRetired: true }],
  [/(\)|["'])(\s*:\s*)(["'])rightkit\3(?=\s*[;,)\n])/g, "$1$2$3rustright$3", { lineMust: /\?/ }],
  [/\b((?![A-Z0-9_]*RETIRED)[A-Z][A-Z0-9_]*(?:COMMAND|CMD|BIN|BINARY|PROGRAM|EXE|CLI|BROKER|CLIENT))(\s*(?::\s*&(?:'static\s+)?str\s*)?=\s*)(["'])rightkit\3/g, "$1$2$3rustright$3", { unlessRetired: true }],
  [/\b(Get-Command|which|where(?:\.exe)?|command -v)(\s+)rightkit\b(?![-.\w])(?=\s*(?:$|[)|;&>"'`\]]|-ErrorAction))/gm, "$1$2rustright"],
  [/(^|[\s(;{`])&(\s+)rightkit\b(?![-.\w])/gm, "$1&$2rustright"],
  [/(^|[{,\s])rightkit(\s*:\s*\[)/gm, "$1rustright$2"],
];
export const RETIRED_ALIAS_EXEMPT = /(^|\/)CHANGELOG\.md$|^docs\/(audits|plans|archive)\/|^docs\/design\/ADR-\d+-.*\.md$|(^|\/)(evidence|release-evidence|receipts?|fixtures?|vendor)\/|adr-\d+-evidence\/|\.evidence\/|\d{4}-\d{2}-\d{2}|(^|\/)(handoffs?|handovers?|reports?|results|experiments|reviews|research|mockups|archive|incidents?|spikes)\/|[^/]*evidence[^/]*\/|\.(jsonl|log|patch|diff)$|\.receipt\.json$|(^|\/)SHA256SUMS$|^ci\/consumers\/|^packages\/ax\/plugin\/schemas\/|^scripts\/embed-export\/|msix-repair-guard\.ps1$|\.lock$|^scripts\/(preflight|preflight\.test|retire-rightkit-alias)\.mjs$|^packages\/release\/app-check(\.test)?\.mjs$/;

export const isGeneratedFile = (text) => /^\s*(?:<!--|\/\/|#)\s*GENERATED FILE\. Do not hand-edit\./.test(String(text).slice(0, 300));

const lineAt = (text, offset) => text.slice(text.lastIndexOf("\n", offset - 1) + 1, (text.indexOf("\n", offset) + 1 || text.length + 1) - 1);

export function retireAliasText(text) {
  let count = 0;
  let out = text;
  const lines = new Set();
  const matches = [];
  for (const [pattern, replacement, { unlessRetired = false, lineMust = null } = {}] of ALIAS_FORMS) {
    const hits = [];
    out = out.replace(pattern, (...m) => {
      const offset = m.at(-2);
      const whole = m.at(-1);
      const line = lineAt(whole, offset);
      if ((unlessRetired && /retired/i.test(line)) || (lineMust && !lineMust.test(line))) return m[0];
      count += 1;
      const at = whole.slice(0, Math.max(0, offset + m[0].search(/rightkit/))).split("\n").length;
      hits.push(at);
      matches.push({ line: at, text: m[0] });
      return replacement.replace(/\$(\d)/g, (_, i) => m[Number(i)] ?? "");
    });
    for (const at of hits) lines.add(at);
  }
  return { text: out, count, lines: [...lines].sort((a, b) => a - b), matches };
}

export const RETIRED_ALIAS_EXCEPTIONS = ".rightkit/retired-alias-exceptions.json";
function readAliasExceptions(root, out) {
  let raw;
  try { raw = fs.readFileSync(path.join(root, RETIRED_ALIAS_EXCEPTIONS), "utf8"); } catch { return []; }
  let list;
  try { list = JSON.parse(raw).exceptions; } catch (error) { out.push({ problem: `${RETIRED_ALIAS_EXCEPTIONS} is not valid JSON (${error.message})`, fix: "fix the file" }); return []; }
  if (!Array.isArray(list)) { out.push({ problem: `${RETIRED_ALIAS_EXCEPTIONS} has no "exceptions" array`, fix: "list {file, line, reason} entries" }); return []; }
  return list.filter((e, i) => {
    const ok = e && typeof e.file === "string" && typeof e.line === "string" && typeof e.match === "string" && e.match.length > 0 && e.line.includes(e.match) && typeof e.reason === "string" && e.reason.trim().length >= 10;
    if (!ok) out.push({ problem: `${RETIRED_ALIAS_EXCEPTIONS} entry ${i} needs file, the exact line text, the exact matched text on it and a reason of 10+ characters`, fix: "complete or remove the entry" });
    return ok;
  });
}

function retiredAlias({ root, files }) {
  const out = [];
  const aliasExceptions = readAliasExceptions(root, out);
  for (const file of files) {
    if (RETIRED_ALIAS_EXEMPT.test(file) || file === RETIRED_ALIAS_EXCEPTIONS) continue;
    const bytes = readBytes(root, file);
    if (bytes === null) continue;
    if (bytes.includes(0) || !bytes.includes("rightkit") || isGeneratedFile(bytes.toString("utf8"))) continue;
    const textLines = bytes.toString("utf8").split("\n");
    const lineOf = (n) => textLines[n - 1]?.replace(/\r$/, "");
    const mine = aliasExceptions.filter((e) => e.file === file);
    const all = retireAliasText(bytes.toString("utf8")).matches;
    const spared = (m) => mine.some((e) => e.line === lineOf(m.line) && e.match === m.text
      && textLines.filter((l) => l.replace(/\r$/, "") === e.line).length === 1
      && all.filter((o) => o.line === m.line && o.text === m.text).length === 1);
    const hits = [...new Set(all.filter((m) => !spared(m)).map((m) => m.line))].sort((a, b) => a - b);
    if (hits.length) out.push({ problem: `${file}:${hits.slice(0, 8).join(",")}${hits.length > 8 ? ",…" : ""} invokes \`rightkit\`, the retired name of the RustRight client`, fix: "use rustright (node <rightkit>/scripts/retire-rightkit-alias.mjs --repo <this repository> rewrites them all)" });
  }
  return out;
}

const FILE_URL_PATHNAME = /new URL\((?:[^()]|\([^()]*\))*import\.meta\.url\s*\)\s*\.pathname/g;
function fileUrls({ root, files }) {
  const out = [];
  for (const file of files) {
    if (!/\.(?:mjs|cjs|js|ts|mts|cts|tsx)$/.test(file) || file.startsWith("vendor/") || file.includes("/node_modules/") || file === "scripts/preflight.mjs") continue;
    const text = readText(root, file);
    if (!text || !text.includes("import.meta.url")) continue;
    for (const m of text.matchAll(FILE_URL_PATHNAME)) {
      const line = text.slice(0, m.index).split("\n").length;
      out.push({ problem: `${file}:${line} turns a file URL into a path with .pathname (C:\\ becomes /C:/ and spaces become %20 on Windows)`, fix: `use fileURLToPath(new URL(..., import.meta.url)) from node:url` });
    }
  }
  return out;
}

const SKIPPED_TREE = /(^|\/)(node_modules|vendor|target)\//;
const scanned = (file) => !SKIPPED_TREE.test(file);
const lineOf = (text, offset) => text.slice(0, offset).split("\n").length;
const blankComments = (text) => text.replace(/^[ \t]*\/\/.*$/gm, (m) => " ".repeat(m.length));
const rustFiles = (files) => files.filter((f) => f.endsWith(".rs") && scanned(f));
const configFiles = (files) => files.filter((f) => /(^|\/)right-release\.config\.(?:mjs|json)$/.test(f) && scanned(f));
const isJsonConfig = (file) => file.endsWith(".json");
function* jsonEntries(node, parentKey = null) {
  if (Array.isArray(node)) { for (const item of node) yield* jsonEntries(item, parentKey); return; }
  if (!node || typeof node !== "object") return;
  for (const [key, value] of Object.entries(node)) { yield [key, value, parentKey]; yield* jsonEntries(value, key); }
}
const jsonKeyOffset = (text, key) => Math.max(0, text.search(new RegExp(`"${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"\\s*:`)));
const dirOf = (file) => path.posix.dirname(file);

// The values rightkit-qa's util::platform() returns (crates/rightkit-qa/src/util.rs). Linux joined darwin and windows there; O2 qualifies
// on Linux, so a Linux-only journey is a real requirement, not one that skips forever (rightkit#2225).
export const QA_PLATFORMS = Object.freeze(["darwin", "windows", "linux"]);
function qaPlatform({ root, files }) {
  const out = [];
  for (const file of rustFiles(files)) {
    const text = readText(root, file);
    if (!text || !text.includes("platform:")) continue;
    for (const m of blankComments(text).matchAll(/([\[,]\s*)"platform:([A-Za-z0-9_-]+)"/g)) {
      m.index += m[1].length; m[0] = m[0].slice(m[1].length); m[1] = m[2];
      if (QA_PLATFORMS.includes(m[1])) continue;
      out.push({ file, subject: `platform:${m[1]}`, problem: `${file}:${lineOf(text, m.index)} requirement ${m[0]} never matches (rightkit-qa platform() is "darwin", "windows" or "linux"), so the test skips forever`, fix: `spell it "platform:darwin", "platform:windows" or "platform:linux"` });
    }
  }
  return out;
}

export function cargoTestTargets(text) {
  const targets = [];
  let current = null;
  String(text ?? "").split("\n").forEach((raw, i) => {
    const line = raw.replace(/\s+#.*$/, "");
    if (/^\s*\[/.test(line)) {
      current = /^\s*\[\[test\]\]\s*$/.test(line) ? { name: undefined, path: undefined, harness: true, line: i + 1 } : null;
      if (current) targets.push(current);
      return;
    }
    if (!current) return;
    const kv = /^\s*([A-Za-z_-]+)\s*=\s*(.*?)\s*$/.exec(line);
    if (!kv) return;
    if (kv[1] === "name" || kv[1] === "path") current[kv[1]] = /^"([^"]*)"$/.exec(kv[2])?.[1];
    else if (kv[1] === "harness") current.harness = kv[2] !== "false";
  });
  return targets;
}

const TOP_LEVEL_MAIN = /^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+main\s*\(/m;
function testHarness({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f))) {
    const text = readText(root, file);
    if (!text || !text.includes("[[test]]")) continue;
    for (const t of cargoTestTargets(text)) {
      if (!t.harness || (!t.name && !t.path)) continue;
      const base = dirOf(file);
      const candidates = t.path ? [path.posix.join(base, t.path)] : [path.posix.join(base, "tests", `${t.name}.rs`), path.posix.join(base, "tests", t.name ?? "", "main.rs")];
      const source = candidates.map((c) => readText(root, c)).find((s) => s !== null);
      if (source === undefined || source === null || !TOP_LEVEL_MAIN.test(blankComments(source))) continue;
      out.push({ file, subject: t.name ?? path.posix.basename(t.path, ".rs"), problem: `${file}:${t.line} [[test]] ${t.name ?? t.path} defines fn main but does not set harness = false: cargo test runs it as a libtest target, ignores main and passes with 0 tests`, fix: "add harness = false to the [[test]] table, or turn main into #[test] functions" });
    }
  }
  return out;
}

function scenarioSkip({ root, files }) {
  const out = [];
  for (const file of rustFiles(files)) {
    const text = readText(root, file);
    if (!text || !text.includes(".scenario(") || !text.includes("SKIP")) continue;
    const lines = text.split("\n");
    let ordinal = 0;
    lines.forEach((line, i) => {
      if (!/\be?println!\s*\(\s*"SKIP/.test(line) || /^\s*\/\//.test(line)) return;
      ordinal += 1;
      if (!lines.slice(i, i + 4).some((l) => /\breturn\s*;/.test(l))) return;
      out.push({ file, subject: `${file}#${ordinal}`, problem: `${file}:${i + 1} prints SKIP and returns inside a scenario test: the skip reports green`, fix: "fail the test (panic or assert) when the scenario cannot run, or mark it #[ignore = \"why\"] so the skip is counted" });
    });
  }
  return out;
}

function braceBlock(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth += 1;
    else if (text[i] === "}" && --depth === 0) return text.slice(open, i + 1);
  }
  return "";
}

function ownKeys(block) {
  let depth = 0;
  let out = "";
  for (const ch of block) {
    if (ch === "{") { depth += 1; out += depth === 1 ? ch : " "; }
    else if (ch === "}") { depth -= 1; out += depth === 0 ? ch : " "; }
    else out += depth === 1 || ch === "\n" ? ch : " ";
  }
  return out;
}

function afterProgramSeparator(text, offset) {
  let depth = 0;
  let start = -1;
  for (let i = offset - 1; i >= 0; i--) {
    const ch = text[i];
    if (ch === "]") depth += 1;
    else if (ch === "[") { if (depth === 0) { start = i; break; } depth -= 1; }
  }
  return start >= 0 && /(["'])--\1\s*[,\]]/.test(text.slice(start, offset));
}

const cargoProfiles = (text) => new Set([...String(text ?? "").matchAll(/^\s*\[profile\.("[^"]+"|[A-Za-z0-9_-]+)/gm)].map((m) => m[1].replaceAll('"', "")));
const BUILTIN_PROFILES = new Set(["dev", "release", "test", "bench"]);
const RELEASE_PROVIDERS = new Set(["r2-rightapps", "github-releases", "app-store-connect", "google-play"]);

function profilesFor(root, files, dir) {
  let first = null;
  for (let d = dir; ; d = dirOf(d)) {
    const text = readText(root, d === "." ? "Cargo.toml" : `${d}/Cargo.toml`);
    if (text !== null) { first ??= text; if (/^\s*\[workspace\]/m.test(text)) return cargoProfiles(text); }
    if (d === ".") break;
  }
  if (first !== null) return cargoProfiles(first);
  return new Set(files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f)).flatMap((f) => [...cargoProfiles(readText(root, f))]));
}

function releaseConfig({ root, files }) {
  const out = [];
  for (const file of configFiles(files)) {
    const raw = readText(root, file);
    if (raw === null) continue;
    const text = isJsonConfig(file) ? raw : blankComments(raw);
    const add = (kind, value, offset, why, fix) => out.push({ file, subject: `${kind}:${value}`, problem: `${file}:${lineOf(text, offset)} ${why}`, fix });
    const badProvider = (provider, offset) => add("provider", provider, offset, `distribution provider "${provider}" is refused by packages/release/publish-update.mjs (it takes r2-rightapps or github-releases)`, 'set provider: "r2-rightapps" (private) or "github-releases" (public)');
    const keyFile = (value, offset) => add("keyFile", value.slice(0, 60), offset, "updater keyFile: sign-updater.mjs refuses --key-file; updater keys come from the OS credential provider", "remove keyFile; the updater key is read from the credential store");
    const profiles = [];
    if (isJsonConfig(file)) {
      let config;
      try { config = JSON.parse(raw.replace(/^\uFEFF/, "")); } catch (error) {
        add("json", "invalid", 0, `is not valid JSON (${error.message}): right-release refuses to load it`, "fix the JSON; the release config is strict JSON (no comments or trailing commas)");
        continue;
      }
      for (const [key, value, parent] of jsonEntries(config)) {
        if (key === "provider" && parent === "distribution" && typeof value === "string" && !RELEASE_PROVIDERS.has(value)) badProvider(value, text.indexOf(JSON.stringify(value)));
        if (key === "keyFile" && parent === "updater") keyFile(JSON.stringify(value), jsonKeyOffset(text, "keyFile"));
        if (key === "profile" && (parent === "winPackage" || parent === "macPackage") && typeof value === "string") profiles.push([value, text.indexOf(JSON.stringify(value))]);
      }
    } else {
      for (const d of text.matchAll(/\bdistribution\s*[:=]\s*\{/g)) {
        const open = d.index + d[0].length - 1;
        const own = ownKeys(braceBlock(text, open));
        for (const m of own.matchAll(/\bprovider\s*:\s*(["'`])([^"'`]+)\1/g)) if (!RELEASE_PROVIDERS.has(m[2])) badProvider(m[2], open + m.index);
      }
      for (const m of text.matchAll(/\bupdater\s*:\s*\{/g)) {
        const block = braceBlock(text, m.index + m[0].length - 1);
        const key = /\bkeyFile\s*:\s*([^,\n}]+)/.exec(block);
        if (key) keyFile(key[1].trim(), m.index + key.index);
      }
    }
    const cargoArgument = (offset) => !afterProgramSeparator(text, offset);
    profiles.push(...[...text.matchAll(/(["'])--profile\1\s*,\s*(["'])([^"']+)\2/g)].filter((m) => cargoArgument(m.index)).map((m) => [m[3], m.index])
      .concat([...text.matchAll(/(["'])--profile=([^"']+)\1/g)].filter((m) => cargoArgument(m.index)).map((m) => [m[2], m.index]))
      .concat([...text.matchAll(/\bPROFILE\s*(?:\?\?|\|\|)\s*(["'])([^"']+)\1/g)].map((m) => [m[2], m.index])));
    if (profiles.length) {
      const defined = profilesFor(root, files, dirOf(file));
      for (const [name, offset] of profiles) {
        if (!BUILTIN_PROFILES.has(name) && !defined.has(name)) add("profile", name, offset, `Cargo profile "${name}" is not dev, release, test or bench and no [profile.${name}] is in the nearest workspace Cargo.toml (cargo refuses it)`, `define [profile.${name}] in the workspace Cargo.toml, or name an existing profile`);
      }
    }
  }
  return out;
}

const packageManifests = (root, files) => files.filter((f) => /(^|\/)package\.json$/.test(f) && scanned(f)).map((file) => ({ file, text: readText(root, file), manifest: readJson(root, file) })).filter((p) => p.manifest?.scripts && typeof p.manifest.scripts === "object");
const scriptLine = (text, name) => lineOf(text, Math.max(0, text.indexOf(JSON.stringify(name))));

function skipChecks({ root, files }) {
  const out = [];
  for (const { file, text, manifest } of packageManifests(root, files)) {
    for (const [name, command] of Object.entries(manifest.scripts)) {
      if (typeof command === "string" && /\bright-release\b/.test(command) && /(^|\s)--skip-checks(\s|=|$)/.test(command)) out.push({ file, subject: name, problem: `${file}:${scriptLine(text, name)} script "${name}" runs right-release with --skip-checks`, fix: "drop --skip-checks; fix the finding it hides, or record a reviewed exception in the release config" });
    }
  }
  return out;
}

function qaDevServer({ root, files }) {
  const out = [];
  for (const { file, text, manifest } of packageManifests(root, files)) {
    for (const [name, command] of Object.entries(manifest.scripts)) {
      if (/^qa/.test(name) && typeof command === "string" && /\btauri\s+dev\b/.test(command)) out.push({ file, subject: name, problem: `${file}:${scriptLine(text, name)} script "${name}" runs \`tauri dev\`: a debug build without custom-protocol loads the dev server, so QA tests the dev server, not the app`, fix: "run QA against the built app (tauri build --debug with custom-protocol, or the installed app)" });
    }
  }
  return out;
}

const DEV_UNVERIFIED = /\bDevFfmpeg\s*::\s*unverified\b/g;
const DEV_OVERRIDES_PREDICATE = String.raw`(?:feature\s*=\s*"dev-overrides"|any\s*\(\s*(?:test\s*,\s*feature\s*=\s*"dev-overrides"|feature\s*=\s*"dev-overrides"\s*,\s*test)\s*\))`;
const DEV_OVERRIDES_GATE = new RegExp(String.raw`#\s*\[\s*cfg\s*\(\s*${DEV_OVERRIDES_PREDICATE}\s*\)\s*\]`, "g");
const DEV_OVERRIDES_FILE_GATE = new RegExp(String.raw`^(?:\s*#\s*!\s*\[[^\]]*\])*\s*#\s*!\s*\[\s*cfg\s*\(\s*${DEV_OVERRIDES_PREDICATE}\s*\)\s*\]`);
const ITEM_START = /^(?:(?:pub|fn|const|static|mod|impl|struct|enum|union|trait|type|use|unsafe|async|extern|let|macro_rules)\b|\{)/;
const NON_CODE = /\/\/[^\n]*|\/\*[\s\S]*?\*\/|b?r(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|[^\n])|[^\\'\n])'/g;
const blankNonCode = (text) => text.replace(NON_CODE, (m) => m.replace(/[^\n]/g, " "));

function devOverrideItems(text, prose) {
  const spans = [];
  for (const gate of text.matchAll(DEV_OVERRIDES_GATE)) {
    if (prose[gate.index] !== "#") continue;
    let brackets = 0;
    let braces = 0;
    let end = prose.length;
    let first = gate.index + gate[0].length;
    for (let attribute = /^\s*#\s*\[/.exec(prose.slice(first)); attribute; attribute = /^\s*#\s*\[/.exec(prose.slice(first))) {
      let depth = 1;
      first += attribute[0].length;
      for (; first < prose.length && depth > 0; first++) depth += prose[first] === "[" ? 1 : prose[first] === "]" ? -1 : 0;
    }
    const item = ITEM_START.test(prose.slice(first).trimStart());
    for (let i = gate.index + gate[0].length; i < prose.length; i++) {
      const c = prose[i];
      if (c === "(" || c === "[") brackets += 1;
      else if (c === ")" || c === "]") brackets -= 1;
      else if (c === "{") braces += 1;
      else if (c === "}") braces -= 1;
      if (braces < 0 || brackets < 0) { end = i; break; }
      if (!item && c === "," && brackets === 0 && braces === 0) { end = i + 1; break; }
      if (brackets === 0 && braces === 0 && (c === ";" || c === "}")) { end = i + 1; break; }
    }
    spans.push([gate.index, end]);
  }
  return spans;
}

function ffmpegReleaseEscape({ root, files }) {
  const out = [];
  for (const file of rustFiles(files)) {
    if (/(^|\/)tests\//.test(file) || /(^|\/)(?:tests|[^/]*_tests?)\.rs$/.test(file) || /(^|\/)crates\/rightkit-ffmpeg\//.test(file)) continue;
    const text = readText(root, file);
    if (!text || !/allow_in_release_builds|DevFfmpeg\s*::\s*unverified/.test(text) || /^\s*#!\[cfg\(test\)\]/m.test(text)) continue;
    const testModule = /^#\[cfg\(test\)\]/m.exec(text)?.index ?? Infinity;
    const prose = blankNonCode(text);
    const gated = devOverrideItems(text, prose);
    const allow = [...blankComments(text).matchAll(/allow_in_release_builds/g)].find((m) => m.index < testModule);
    const fileGated = DEV_OVERRIDES_FILE_GATE.test(text.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " ")));
    const unverified = fileGated ? undefined : [...prose.matchAll(DEV_UNVERIFIED)].find((m) => m.index < testModule && !gated.some(([from, to]) => m.index >= from && m.index < to));
    const uses = [];
    const fixes = [];
    if (allow) { uses.push(`${file}:${lineOf(text, allow.index)} uses allow_in_release_builds`); fixes.push("remove it from non-test code; only tests and crates/rightkit-ffmpeg itself may name it"); }
    if (unverified) { uses.push(`${file}:${lineOf(text, unverified.index)} uses DevFfmpeg::unverified`); fixes.push('resolve the binary with rightkit_ffmpeg::resolve_ffmpeg_handle, which refuses in release builds; keep DevFfmpeg::unverified in tests or under #[cfg(any(test, feature = "dev-overrides"))] (or #![cfg(...)] at the top of the file)'); }
    if (uses.length) out.push({ file, subject: file, problem: `${uses.join(" and ")} outside test code: a release build could ship what the ffmpeg gate refuses`, fix: fixes.join("; ") });
  }
  return out;
}

function switchesInventory({ root, files }) {
  const out = [];
  for (const file of configFiles(files)) {
    const raw = readText(root, file);
    if (raw === null) continue;
    const text = isJsonConfig(file) ? raw : blankComments(raw);
    const dir = dirOf(file);
    let block;
    let named;
    if (isJsonConfig(file)) {
      let config;
      try { config = JSON.parse(raw.replace(/^\uFEFF/, "")); } catch { config = null; }
      const switches = config?.releaseSwitches;
      if (switches && typeof switches === "object") block = { index: jsonKeyOffset(text, "releaseSwitches") };
      if (typeof switches?.inventory === "string") named = switches.inventory;
    } else {
      block = /\breleaseSwitches\s*:\s*\{/.exec(text);
      named = block ? /\binventory\s*:\s*(["'`])([^"'`]+)\1/.exec(braceBlock(text, block.index + block[0].length - 1))?.[2] : undefined;
    }
    const inventory = path.posix.normalize(path.posix.join(dir, named ?? "switches.json"));
    if (fs.existsSync(path.join(root, inventory))) continue;
    out.push({ file, subject: dir, problem: `${file}:${block ? lineOf(text, block.index) : 1} has no switches inventory (${inventory} does not exist)`, fix: named ? `commit ${inventory} or point releaseSwitches.inventory at the app's inventory` : `add ${path.posix.join(dir, "switches.json")} listing the app's QA and dev switches (see packages/release/fixtures/release-switches/app/switches.json)` });
  }
  return out;
}

// A JavaScript object or array literal read as data, never run: strings, numbers, booleans, null, plain or quoted keys,
// nested objects and arrays, comments and trailing commas. Any other value (a name, a call, a spread, a template with ${})
// reads as UNREADABLE in its place, and an object with an entry it cannot read carries [UNREADABLE]: true.
export const UNREADABLE = Symbol("unreadable");
export function readJsLiteral(text, start) {
  let i = start;
  const space = () => {
    for (;;) {
      while (i < text.length && /\s/.test(text[i])) i += 1;
      if (text.startsWith("//", i)) { const n = text.indexOf("\n", i); i = n < 0 ? text.length : n; }
      else if (text.startsWith("/*", i)) { const n = text.indexOf("*/", i + 2); i = n < 0 ? text.length : n + 2; }
      else return;
    }
  };
  const quoted = () => {
    const q = text[i];
    let out = "";
    let plain = true;
    for (i += 1; i < text.length; i += 1) {
      const ch = text[i];
      if (ch === q) { i += 1; return plain ? out : UNREADABLE; }
      if (ch === "\\") { i += 1; out += { n: "\n", t: "\t", r: "\r" }[text[i]] ?? text[i]; continue; }
      if (q === "`" && ch === "$" && text[i + 1] === "{") plain = false;
      if (ch === "\n" && q !== "`") plain = false;
      out += ch;
    }
    return UNREADABLE;
  };
  const skip = () => {
    let depth = 0;
    while (i < text.length) {
      const ch = text[i];
      if (ch === '"' || ch === "'" || ch === "`") { quoted(); continue; }
      if (text.startsWith("//", i) || text.startsWith("/*", i)) { space(); continue; }
      if ("([{".includes(ch)) depth += 1;
      else if (")]}".includes(ch)) { if (depth === 0) return; depth -= 1; }
      else if (ch === "," && depth === 0) return;
      i += 1;
    }
  };
  const ends = () => { space(); return i >= text.length || text[i] === "," || text[i] === "]" || text[i] === "}"; };
  const value = () => {
    space();
    const ch = text[i];
    if (ch === "{" || ch === "[") {
      const object = ch === "{";
      const out = object ? {} : [];
      const close = object ? "}" : "]";
      i += 1;
      for (;;) {
        space();
        if (i >= text.length) return UNREADABLE;
        if (text[i] === close) { i += 1; return out; }
        if (object) {
          let name;
          if (text[i] === '"' || text[i] === "'") name = quoted();
          else { name = /^[A-Za-z_$][\w$]*/.exec(text.slice(i, i + 256))?.[0]; if (name) i += name.length; }
          space();
          if (typeof name !== "string" || text[i] !== ":") { skip(); out[UNREADABLE] = true; }
          else { i += 1; out[name] = value(); }
        } else if (text.startsWith("...", i)) { skip(); out.push(UNREADABLE); }
        else out.push(value());
        space();
        if (text[i] === ",") i += 1;
        else if (text[i] !== close) return UNREADABLE;
      }
    }
    if (ch === '"' || ch === "'" || ch === "`") { const s = quoted(); if (ends()) return s; skip(); return UNREADABLE; }
    const word = /^(?:true|false|null|-?\d+(?:\.\d+)?)(?![\w$.])/.exec(text.slice(i, i + 64))?.[0];
    if (word) { i += word.length; if (ends()) return JSON.parse(word); }
    skip();
    return UNREADABLE;
  };
  return value();
}

// The release settings the source switch scan reads: releaseSwitches and the target names. A JSON config is parsed; a
// legacy .mjs config is read as a literal, never imported. null: the config cannot be read.
function releaseSwitchSettings(file, raw) {
  if (isJsonConfig(file)) {
    try { const config = JSON.parse(raw.replace(/^﻿/, "")); return { switches: config?.releaseSwitches, targets: config?.targets }; } catch { return null; }
  }
  const located = blankComments(raw);
  const at = (key) => { const m = new RegExp(`\\b${key}\\s*:\\s*\\{`).exec(located); return m ? readJsLiteral(raw, m.index + m[0].length - 1) : undefined; };
  return { switches: at("releaseSwitches"), targets: at("targets") };
}

// G31: the package's source switch inventory, run on the committed tree so its findings stop the check, not the early
// release build after the compile stage (Pulse Tier 1 t6 compiled 156 s, then stopped on two of them; rightkit#1514).
// Same sourceSwitchFindings, inventory, nonShipped skip roots, forbid names and envHelpers as prebuild-gates'
// release-switches gate for a non-iOS target. A releaseSwitches, inventory or nonShipped it cannot read as a literal skips
// the app (a lost skip root would add findings the package does not make); an unreadable forbid or envHelpers is left out,
// which only drops findings. The package scan stays the authority; this rule only moves its findings into the check.
// releaseApps (--release-app <dir>, which the gate passes at the release tier for the app a package run builds): the configs it
// scans. None named, no app is built (a unit run, RightKit's own preflight), so nothing is scanned.
function sourceSwitchInventory({ root, files, releaseApps = null }) {
  const out = [];
  if (!releaseApps?.length) return out;
  for (const file of configFiles(files)) {
    if (!releaseApps.includes(dirOf(file))) continue;
    const raw = readText(root, file);
    if (raw === null) continue;
    const settings = releaseSwitchSettings(file, raw);
    if (!settings) continue;
    const { targets } = settings;
    const names = targets && typeof targets === "object" && !Array.isArray(targets) ? Object.keys(targets) : [];
    if (names.length && names.every((name) => name === "ios")) continue;
    const s = settings.switches ?? {};
    if (s === UNREADABLE || typeof s !== "object" || Array.isArray(s) || s[UNREADABLE]) continue;
    if (s.inventory !== undefined && typeof s.inventory !== "string") continue;
    if (s.nonShipped !== undefined && !(Array.isArray(s.nonShipped) && s.nonShipped.every((e) => e && typeof e === "object" && typeof e.dir === "string"))) continue;
    const dir = dirOf(file) === "." ? "" : dirOf(file);
    const inventory = path.posix.normalize(path.posix.join(dir, s.inventory ?? "switches.json"));
    const inventoryText = readText(root, inventory);
    if (inventoryText === null) continue;
    const findings = sourceSwitchFindings({
      sourceRoot: path.join(root, dir),
      inventoryText,
      inventoryLabel: path.posix.relative(dir || ".", inventory),
      skipRoots: (s.nonShipped ?? []).map((entry) => entry.dir),
      extraDeny: Array.isArray(s.forbid) ? s.forbid.filter((n) => typeof n === "string" || typeof n?.name === "string") : [],
      envHelpers: Array.isArray(s.envHelpers) && s.envHelpers.every((n) => typeof n === "string") ? s.envHelpers : undefined,
    });
    for (const finding of findings) {
      const where = String(finding.file ?? "").replace(/\\/g, "/");
      const shown = dir ? path.posix.join(dir, where) : where;
      out.push({
        file: shown.replace(/:\d+$/, "") || inventory,
        subject: `${dir || "."}:${finding.rule}:${where}`,
        problem: `${shown}: ${finding.reason} (the release build's source switch inventory refuses this at package, after the compile stage)`,
        fix: `register the read in ${inventory} or take it out of release code; a handoff switch is removed from the environment at its clearedAt anchor (packages/release/README.md, "switches.json")`,
      });
    }
  }
  return out;
}

const SPEECH_FREE = /^swift\/RightKitSwift\/(?:Sources|Tests)\/.+\.swift$/;
const IMPORT_SPEECH = /^[ \t]*(?:@\w+(?:\([^)]*\))?[ \t]+)*(?:(?:public|internal|package|private|fileprivate|open)[ \t]+)?import[ \t]+(?:(?:struct|class|enum|protocol|typealias|func|var|let)[ \t]+)?Speech\b/m;
function speechLink({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => SPEECH_FREE.test(f))) {
    const text = readText(root, file);
    if (text === null) continue;
    const hit = IMPORT_SPEECH.exec(blankComments(text));
    if (hit) out.push({ file, subject: file, problem: `${file}:${lineOf(text, hit.index)} imports Speech: RightKitSwift must not link Speech.framework (Apple Speech was removed, rightkit#978)`, fix: "delete the import; Parakeet and Whisper are the only speech engines" });
  }
  return out;
}

const E2E_DRIVER_MODULES = new Set(["harness", "control", "suite", "scenario", "engine", "in_app", "interactive", "page", "browser", "android"]);
const E2E_GUARD_TARGET = "qa_surface_guard";
const E2E_NAME_ONLY = /-e2e$|^qa-/;

const unquote = (text) => String(text).replace(/^(["'])(.*)\1$/, "$2");
const escapeRegExp = (text) => String(text).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const tomlPath = (text) => [...String(text).matchAll(/"([^"]*)"|'([^']*)'|([^\s.'"]+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
const tomlStrings = (text) => [...String(text).matchAll(/"([^"]*)"|'([^']*)'/g)].map((m) => m[1] ?? m[2]);
const uncomment = (line) => line.replace(/^\s*#.*$/, "").replace(/\s+#.*$/, "");

function parseCargoManifest(text) {
  const manifest = { name: null, workspace: false, members: [], exclude: [], defaultMembers: null, dependencies: [], workspaceDependencies: new Map(), tests: [], bins: [] };
  const entries = new Map();
  const dependency = (table, key) => {
    const id = `${table}\0${key}`;
    if (!entries.has(id)) { const entry = { key, optional: false, package: undefined, workspace: false }; entries.set(id, entry); manifest.dependencies.push(entry); }
    return entries.get(id);
  };
  const setAttribute = (entry, attribute, value) => {
    if (attribute === "optional") entry.optional = entry.optional || value === "true";
    else if (attribute === "package") entry.package = tomlStrings(value)[0] ?? entry.package;
    else if (attribute === "workspace") entry.workspace = entry.workspace || value === "true";
  };
  const setInline = (entry, value) => {
    if (/\boptional\s*=\s*true\b/.test(value)) entry.optional = true;
    const renamed = /\bpackage\s*=\s*(?:"([^"]+)"|'([^']+)')/.exec(value);
    if (renamed) entry.package = renamed[1] ?? renamed[2];
    if (/\bworkspace\s*=\s*true\b/.test(value)) entry.workspace = true;
  };
  const lines = String(text ?? "").split("\n");
  let section = { kind: "other" };
  for (let i = 0; i < lines.length; i++) {
    const line = uncomment(lines[i]);
    const header = /^\s*(\[\[?)\s*(.+?)\s*\]\]?\s*$/.exec(line);
    if (header) {
      const parts = tomlPath(header[2]);
      if (header[1] === "[[") {
        const item = parts[0] === "test" || parts[0] === "bin" ? { name: undefined, path: undefined } : null;
        if (item) manifest[parts[0] === "test" ? "tests" : "bins"].push(item);
        section = item ? { kind: "target", item } : { kind: "other" };
        continue;
      }
      const at = parts[0] === "dependencies" || parts[0] === "dev-dependencies" ? 0 : parts[0] === "target" && (parts[2] === "dependencies" || parts[2] === "dev-dependencies") ? 2 : -1;
      if (parts[0] === "package" && parts.length === 1) section = { kind: "package" };
      else if (parts[0] === "workspace") {
        manifest.workspace = true;
        section = parts.length === 1 ? { kind: "workspace" } : parts[1] === "dependencies" ? (parts.length === 2 ? { kind: "workspace-dependencies" } : { kind: "workspace-dependency", key: parts[2] }) : { kind: "other" };
      } else if (at >= 0) section = parts.length === at + 1 ? { kind: "dependencies", table: parts.join(".") } : { kind: "dependency", table: parts.slice(0, at + 1).join("."), key: parts[at + 1] };
      else section = { kind: "other" };
      continue;
    }
    const kv = /^\s*("[^"]+"|'[^']+'|[A-Za-z0-9_-]+)(?:\s*\.\s*("[^"]+"|'[^']+'|[A-Za-z0-9_-]+))?\s*=\s*(.*?)\s*$/.exec(line);
    if (!kv) continue;
    const key = unquote(kv[1]);
    const attribute = kv[2] === undefined ? undefined : unquote(kv[2]);
    const value = kv[3];
    switch (section.kind) {
      case "package":
        if (key === "name" && attribute === undefined) manifest.name = tomlStrings(value)[0] ?? null;
        break;
      case "workspace":
        if ((key === "members" || key === "exclude" || key === "default-members") && attribute === undefined) {
          let list = value;
          if (list.startsWith("[")) while (!list.includes("]") && i + 1 < lines.length) list += ` ${uncomment(lines[++i])}`;
          if (key === "default-members") manifest.defaultMembers = [...(manifest.defaultMembers ?? []), ...tomlStrings(list)];
          else manifest[key].push(...tomlStrings(list));
        }
        break;
      case "target":
        if ((key === "name" || key === "path") && attribute === undefined) section.item[key] = tomlStrings(value)[0];
        break;
      case "dependencies":
        if (attribute === undefined) setInline(dependency(section.table, key), value); else setAttribute(dependency(section.table, key), attribute, value);
        break;
      case "dependency":
        if (attribute === undefined) setAttribute(dependency(section.table, section.key), key, value);
        break;
      case "workspace-dependencies":
        if (attribute === undefined) manifest.workspaceDependencies.set(key, /\bpackage\s*=\s*(?:"([^"]+)"|'([^']+)')/.exec(value)?.slice(1).find(Boolean) ?? key);
        else if (attribute === "package") manifest.workspaceDependencies.set(key, tomlStrings(value)[0] ?? key);
        break;
      case "workspace-dependency":
        if (key === "package" && attribute === undefined) manifest.workspaceDependencies.set(section.key, tomlStrings(value)[0] ?? section.key);
        else if (!manifest.workspaceDependencies.has(section.key)) manifest.workspaceDependencies.set(section.key, section.key);
        break;
      default:
    }
  }
  return manifest;
}

function memberPattern(glob) {
  const source = String(glob).replace(/^\.\//, "").replace(/\/+$/, "").split("**").map((part) => part.replace(/[.+^$(){}|\\]/g, "\\$&").replace(/\*/g, "[^/]*").replace(/\?/g, "[^/]")).join(".*");
  try { return new RegExp(`^${source}$`); } catch { return /$^/; }
}

function namesDriverModule(source, names) {
  const text = source.replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " ")).replace(/\/\/[^\n]*/g, "");
  for (const name of names) {
    for (const m of text.matchAll(new RegExp(`(?<!\\w)${escapeRegExp(name)}\\s*::\\s*(\\{|[A-Za-z_]\\w*)`, "g"))) {
      if (m[1] !== "{") { if (E2E_DRIVER_MODULES.has(m[1])) return true; continue; }
      const list = braceBlock(text, m.index + m[0].length - 1).slice(1, -1);
      let depth = 0, item = "";
      const items = [];
      for (const ch of list) {
        if (ch === "{") depth += 1; else if (ch === "}") depth -= 1;
        if (ch === "," && depth === 0) { items.push(item); item = ""; } else item += ch;
      }
      items.push(item);
      if (items.some((it) => E2E_DRIVER_MODULES.has(/^\s*([A-Za-z_]\w*)/.exec(it)?.[1]))) return true;
    }
  }
  return false;
}

export function e2eCrates(root, files) {
  const manifests = new Map();
  for (const file of files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f))) {
    const text = readText(root, file);
    if (text !== null) manifests.set(dirOf(file), parseCargoManifest(text));
  }
  const ownerOf = (file) => {
    for (let dir = dirOf(file); ; dir = dirOf(dir)) {
      const manifest = manifests.get(dir);
      if (manifest) return manifest.name === null ? null : dir;
      if (dir === ".") return null;
    }
  };
  const packageOf = (dep, dir) => {
    if (dep.package) return dep.package;
    if (dep.workspace) {
      for (let d = dir; ; d = dirOf(d)) {
        const inherited = manifests.get(d)?.workspaceDependencies.get(dep.key);
        if (inherited) return inherited;
        if (d === ".") break;
      }
    }
    return dep.key;
  };
  const identifiers = new Map();
  for (const [dir, manifest] of manifests) {
    if (manifest.name === null) continue;
    const names = manifest.dependencies.filter((dep) => !dep.optional && packageOf(dep, dir) === "rightkit-qa").map((dep) => dep.key.replaceAll("-", "_"));
    if (names.length) identifiers.set(dir, [...new Set(names)]);
  }
  const driving = new Set();
  if (identifiers.size) {
    for (const file of rustFiles(files)) {
      const dir = ownerOf(file);
      if (dir === null || !identifiers.has(dir) || driving.has(dir) || (dir === "." ? file : file.slice(dir.length + 1)).startsWith("examples/")) continue;
      const text = readText(root, file);
      if (text !== null && identifiers.get(dir).some((name) => text.includes(name)) && namesDriverModule(text, identifiers.get(dir))) driving.add(dir);
    }
  }
  const crates = [...driving].sort().map((dir) => {
    const manifest = manifests.get(dir);
    const within = (file) => (dir === "." ? file : file.startsWith(`${dir}/`) ? file.slice(dir.length + 1) : null);
    const tests = new Set(manifest.tests.map((t) => t.name).filter(Boolean));
    const bins = new Set(manifest.bins.map((b) => b.name).filter(Boolean));
    for (const file of files) {
      const rel = within(file);
      if (rel === null || !scanned(file) || ownerOf(file) !== dir) continue;
      const test = /^tests\/([^/]+)(?:\.rs|\/main\.rs)$/.exec(rel);
      if (test) tests.add(test[1]);
      const bin = /^src\/bin\/([^/]+)(?:\.rs|\/main\.rs)$/.exec(rel);
      if (bin) bins.add(bin[1]);
      if (rel === "src/main.rs") bins.add(manifest.name);
    }
    return { name: manifest.name, dir, tests, bins };
  });
  const nameOnly = [...manifests].filter(([dir, m]) => m.name !== null && E2E_NAME_ONLY.test(m.name) && !driving.has(dir)).map(([, m]) => m.name).sort();
  const membersOf = (wsDir, { defaultOnly = false } = {}) => {
    const ws = manifests.get(wsDir);
    if (!ws?.workspace) return [];
    const included = (defaultOnly && ws.defaultMembers !== null ? ws.defaultMembers : ws.members).map(memberPattern);
    const excluded = ws.exclude.map((x) => String(x).replace(/^\.\//, "").replace(/\/+$/, ""));
    return crates.filter((c) => {
      if (c.dir === wsDir) return true;
      const rel = wsDir === "." ? c.dir : c.dir.startsWith(`${wsDir}/`) ? c.dir.slice(wsDir.length + 1) : null;
      return rel !== null && !manifests.get(c.dir).workspace && included.some((re) => re.test(rel)) && !excluded.some((x) => rel === x || rel.startsWith(`${x}/`));
    });
  };
  return { crates, nameOnly, manifests, membersOf };
}

const CARGO_COMMAND = /(?<![\w-])((?:(?:rustright|rightkit)\s+)?cargo)\s+(?:\+\S+\s+)?(test|run|nextest)\b([^&;|`\n]*)/g;
const CD_COMMAND = /(?<![\w./-])(?:cd|Set-Location)\s+(?:-(?:Path|LiteralPath)\s+)?("[^"]*"|'[^']*'|[^\s;&|)]+)/gi;
const COMMENT_LINE = /^\s*(?:#|\/\/|\/?\*|;|::|REM\b)/i;
const QA_RUNNER = /\brightkit-qa(?:\.exe)?\s+(?:run-tests|journeys\s+run)\b/;
const NEXTEST_NO_TESTS = new Set("list archive show-config self help".split(" "));
const HISTORY_DOC = /^docs\/(?:archive|plans|provenance|handoff[^/]*)\/|(?:^|\/)(?:tasks|evidence)\/|(?:^|\/)(?:changelog|pending|status|state)\.md$/i;
const HOOK_FILE = /(?:^|\/)(?:\.githooks|\.husky|githooks)\/(?!_\/)[^/]+/;
const WORKFLOW_FILE = /^\.github\/(?:workflows\/[^/]+|actions\/.+\/action)\.ya?ml$/;
const BUILD_FILE = /(?:^|\/)(?:Makefile|makefile|GNUmakefile|[Jj]ustfile|\.justfile)$|\.mk$/;
const SCRIPT_FILE = /\.(?:sh|bash|zsh|ps1|psm1|bat|cmd|mjs|cjs|js|py)$/i;
const INSTRUCTION_VERB = /\b(?:run|use|execute|invoke|call|type)[*_]*\s*$/i;
const NEGATION = /\b(?:not|never|no longer|avoid|without|instead of|rather than)\b|n't\b/i;
const instructsToRun = (before) => {
  const clause = String(before ?? "").split(/[.;!?]\s+|:\s+/).pop();
  return INSTRUCTION_VERB.test(clause) && !NEGATION.test(clause);
};

function withoutPowerShellBlockComments(lines) {
  let inBlock = false;
  return lines.map(({ no, text }) => {
    let rest = text;
    for (;;) {
      if (!inBlock) {
        const open = /^\s*<#/.exec(rest);
        if (!open) break;
        inBlock = true;
        rest = rest.slice(open[0].length);
      }
      const end = rest.indexOf("#>");
      if (end < 0) { rest = ""; break; }
      inBlock = false;
      rest = rest.slice(end + 2);
    }
    return { no, text: rest };
  });
}

function changeDirectory(cwd, target) {
  const t = unquote(target);
  if (!t || /[$`(%~]/.test(t) || /^([\\/]|[A-Za-z]:)/.test(t) || t === "-") return cwd;
  const next = path.posix.normalize(path.posix.join(cwd, t.replaceAll("\\", "/")));
  return next === ".." || next.startsWith("../") ? cwd : next;
}

function logicalLines(lines, continuation) {
  const out = [];
  let pending = null;
  for (const line of lines) {
    if (!pending && COMMENT_LINE.test(line.text)) continue;
    const text = line.text.replace(/\s+$/, "");
    const joined = pending ? `${pending.text} ${text.trim()}` : text;
    const no = pending?.no ?? line.no;
    if (continuation && text.endsWith(continuation)) { pending = { no, text: joined.slice(0, -continuation.length) }; continue; }
    pending = null;
    out.push({ no, text: joined });
  }
  if (pending) out.push(pending);
  return out;
}

function workflowSteps(text) {
  const lines = text.split("\n");
  const indent = (l) => l.length - l.trimStart().length;
  const steps = [];
  lines.forEach((raw, i) => {
    const m = /^(\s*)(-\s+)?run:\s*(.*?)\s*$/.exec(raw);
    if (!m) return;
    const keyColumn = m[1].length + (m[2]?.length ?? 0);
    const value = m[3];
    let block;
    if (/^[|>][+-]?\d*(?:\s+#.*)?$/.test(value)) {
      block = [];
      for (let j = i + 1; j < lines.length; j++) {
        if (lines[j].trim() === "") continue;
        if (indent(lines[j]) <= keyColumn) break;
        block.push({ no: j + 1, text: lines[j].trim() });
      }
      if (value.startsWith(">") && block.length) block = [{ no: block[0].no, text: block.map((l) => l.text).join(" ") }];
    } else {
      const plain = /^(["'])(.*)\1$/.test(value) ? unquote(value) : value.replace(/\s+#.*$/, "");
      block = plain ? [{ no: i + 1, text: plain }] : [];
    }
    const sibling = (j) => { const k = /^(\s*)(-\s+)?working-directory:\s*(.*?)\s*$/.exec(lines[j]); return k && k[1].length + (k[2]?.length ?? 0) === keyColumn ? unquote(k[3].replace(/\s+#.*$/, "")) : null; };
    let directory = null;
    for (let j = i - 1; j >= 0 && directory === null; j--) {
      if (lines[j].trim() === "") continue;
      directory = sibling(j);
      if (indent(lines[j]) < keyColumn) break;
    }
    for (let j = i + 1; j < lines.length && directory === null; j++) {
      if (lines[j].trim() === "") continue;
      if (indent(lines[j]) < keyColumn) break;
      directory = sibling(j);
    }
    steps.push({ lines: block, cwd: directory === null ? "." : changeDirectory(".", directory) });
  });
  return steps;
}

function markdownUnits(text) {
  const units = [];
  let fence = null;
  text.split("\n").forEach((raw, i) => {
    if (fence) {
      const close = /^\s*(`{3,}|~{3,})\s*$/.exec(raw);
      if (close && close[1][0] === fence.char && close[1].length >= fence.length) { units.push({ lines: fence.lines }); fence = null; } else fence.lines.push({ no: i + 1, text: raw });
      return;
    }
    const open = /^\s*(`{3,}|~{3,})/.exec(raw);
    if (open) { fence = { char: open[1][0], length: open[1].length, lines: [] }; return; }
    for (const span of raw.matchAll(/(`+)(.+?)\1(?!`)/g)) units.push({ lines: [{ no: i + 1, text: span[2].trim() }], inline: true, before: raw.slice(0, span.index) });
  });
  if (fence) units.push({ lines: fence.lines });
  return units;
}

function e2eUnderCargoTest({ root, files }) {
  const layout = e2eCrates(root, files);
  if (!layout.crates.length) return [];
  const out = [];
  const seen = new Set();
  const flagValues = (tokens, ...names) => tokens.flatMap((t, i) => names.flatMap((name) => (t === name ? (i + 1 < tokens.length ? [tokens[i + 1]] : []) : name.startsWith("--") && t.startsWith(`${name}=`) ? [t.slice(name.length + 1)] : [])));
  const manifestDirectory = (value, cwd) => {
    const base = value.replaceAll("\\", "/").replace(/(^|\/)Cargo\.toml$/, "") || ".";
    if (path.posix.isAbsolute(base) || /^[A-Za-z]:/.test(base)) return null;
    for (const from of [cwd, "."]) {
      const dir = path.posix.normalize(path.posix.join(from, base));
      if (dir !== ".." && !dir.startsWith("../") && layout.manifests.has(dir)) return dir;
    }
    return null;
  };
  const nearestManifestDirectory = (cwd) => {
    for (let dir = cwd; ; dir = dirOf(dir)) {
      if (layout.manifests.has(dir)) return dir;
      if (dir === "." || dir === "") return null;
    }
  };
  const selected = (tokens, verb, cwd) => {
    const isRun = verb === "run";
    const picks = new Map();
    const pick = (crate, selector, how = {}) => { if (!picks.has(crate)) picks.set(crate, { selector, ...how }); };
    const packages = flagValues(tokens, "--package", "-p");
    const manifestPaths = flagValues(tokens, "--manifest-path");
    const tests = flagValues(tokens, "--test");
    const wholeWorkspace = tokens.includes("--workspace") || tokens.includes("--all");
    const excluded = new Set(flagValues(tokens, "--exclude"));
    const guardOnly = tests.length > 0 && tests.every((t) => t === E2E_GUARD_TARGET);
    const members = (dir, defaultOnly = false) => layout.membersOf(dir, { defaultOnly }).filter((c) => !excluded.has(c.name));
    if (!guardOnly) {
      for (const p of packages) for (const c of layout.crates.filter((crate) => crate.name === p)) pick(c, `-p ${p}`);
      for (const mp of manifestPaths) {
        const dir = manifestDirectory(mp, cwd);
        if (dir === null) continue;
        for (const c of layout.crates.filter((crate) => crate.dir === dir)) pick(c, `--manifest-path ${mp}`, { manifestPath: mp });
        if (wholeWorkspace) for (const c of members(dir)) pick(c, `--manifest-path ${mp} ${tokens.includes("--workspace") ? "--workspace" : "--all"}`, { wide: true, manifestPath: mp });
      }
      if (wholeWorkspace && !manifestPaths.length) for (const c of members(cwd)) pick(c, tokens.includes("--workspace") ? "--workspace" : "--all", { wide: true });
      const targeted = tests.length > 0 || flagValues(tokens, "--bin", "--example", "--bench").length > 0;
      if (!isRun && !packages.length && !wholeWorkspace && !targeted) {
        for (const [dir, mp] of manifestPaths.length ? manifestPaths.map((m) => [manifestDirectory(m, cwd), m]) : [[nearestManifestDirectory(cwd), null]]) {
          const manifest = dir === null ? undefined : layout.manifests.get(dir);
          if (!manifest?.workspace || manifest.name !== null) continue;
          for (const c of members(dir, true)) pick(c, mp === null ? "" : `--manifest-path ${mp}`, { wide: true, ...(mp === null ? {} : { manifestPath: mp }) });
        }
      }
    }
    if (!packages.length && !manifestPaths.length) {
      for (const t of tests) {
        const owners = t === E2E_GUARD_TARGET ? [] : layout.crates.filter((c) => c.tests.has(t));
        if (owners.length === 1) pick(owners[0], `--test ${t}`);
      }
    }
    if (isRun) for (const b of flagValues(tokens, "--bin")) for (const c of layout.crates.filter((crate) => crate.bins.has(b))) pick(c, `--bin ${b}`);
    return [...picks].map(([crate, how]) => ({ crate, ...how }));
  };
  const fixFor = (crate, verb, tokens, { wide, manifestPath }) => {
    if (verb === "run") {
      const named = flagValues(tokens, "--bin").find((b) => crate.bins.has(b));
      const bin = named ?? (crate.bins.size === 1 ? [...crate.bins][0] : "<bin>");
      return `build it in the broker (rustright cargo build${manifestPath === undefined ? "" : ` --manifest-path ${manifestPath}`} -p ${crate.name} --bin ${bin}) and run the built binary outside the broker (or rightkit-qa journeys run)`;
    }
    const runner = `rightkit-qa run-tests -p ${crate.name} [--test <target>] -- <libtest args>`;
    return wide
      ? `leave it out of the workspace run (--workspace --exclude ${crate.name}), compile it with --no-run and run it outside the broker: ${runner}`
      : `compile it with --no-run and run it outside the broker: ${runner}`;
  };
  const scan = (file, lines, cwd, what, subject, span = null) => {
    for (const { no, text } of lines) {
      if (!/cargo|\bcd\b|Set-Location/i.test(text)) continue;
      const events = [...text.matchAll(CD_COMMAND)].map((m) => ({ at: m.index, cd: m[1] })).concat([...text.matchAll(CARGO_COMMAND)].map((m) => ({ at: m.index, m })));
      for (const event of events.sort((a, b) => a.at - b.at)) {
        if (event.cd !== undefined) { cwd = changeDirectory(cwd, event.cd); continue; }
        const [, client, verb] = event.m;
        let rest = event.m[3];
        for (const quote of ['"', "'"]) {
          if ((rest.split(quote).length - 1) % 2 === 1 && (text.slice(0, event.at).split(quote).length - 1) % 2 === 1) rest = rest.slice(0, rest.indexOf(quote));
        }
        const tokens = (rest.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g) ?? []).map((t) => t.replace(/["']/g, "").replace(/\)+$/, ""));
        const ownArguments = tokens.indexOf("--") < 0 ? tokens : tokens.slice(0, tokens.indexOf("--"));
        const segment = text.slice(Math.max(text.lastIndexOf("&", event.at), text.lastIndexOf(";", event.at), text.lastIndexOf("|", event.at), text.lastIndexOf("`", event.at)) + 1, event.at + event.m[0].length);
        if (span && tokens.length === 0 && text.trim() === event.m[0].trim() && !instructsToRun(span.before)) continue;
        if (ownArguments.includes("--no-run") || QA_RUNNER.test(segment)) continue;
        if (ownArguments.some((t) => t === "--help" || t === "-h" || t === "--version" || t === "-V")) continue;
        if (verb === "nextest" && NEXTEST_NO_TESTS.has(tokens[0])) continue;
        for (const { crate, selector, wide, manifestPath } of selected(ownArguments, verb, cwd)) {
          const key = `${file}\0${no}\0${crate.name}`;
          if (seen.has(key)) continue;
          seen.add(key);
          const via = [client.replace(/\s+/g, " "), verb, selector].filter(Boolean).join(" ");
          out.push({ file, subject: subject ?? crate.name, problem: `${file}:${no} ${what} runs the end-to-end crate ${crate.name} under cargo test (${via}): the test binary runs in the broker's context and holds its compile slot for the whole run`, fix: fixFor(crate, verb, ownArguments, { wide, manifestPath }) });
        }
      }
    }
  };
  for (const { file, text, manifest } of packageManifests(root, files)) {
    for (const [name, command] of Object.entries(manifest.scripts)) {
      if (typeof command === "string") scan(file, [{ no: scriptLine(text, name), text: command }], dirOf(file), `script "${name}"`, name);
    }
  }
  for (const file of files.filter(scanned)) {
    const base = path.posix.basename(file);
    const runbook = (file === "README.md" || file === "AGENTS.md" || file === "CLAUDE.md" || /^docs\/.+\.md$/.test(file)) && !HISTORY_DOC.test(file) && !/\d{4}-\d{2}-\d{2}/.test(base);
    const workflow = WORKFLOW_FILE.test(file);
    const hook = !workflow && HOOK_FILE.test(file);
    const recipe = !workflow && !hook && BUILD_FILE.test(file);
    const script = !workflow && !hook && !recipe && SCRIPT_FILE.test(file);
    if (!(runbook || workflow || hook || recipe || script) || base === "package.json") continue;
    const content = readText(root, file);
    if (content === null || !/cargo/.test(content)) continue;
    const continuation = /\.(?:ps1|psm1)$/i.test(file) ? "`" : /\.(?:bat|cmd)$/i.test(file) ? "^" : "\\";
    const physical = content.split("\n").map((line, i) => ({ no: i + 1, text: line }));
    if (workflow) for (const step of workflowSteps(content)) scan(file, logicalLines(step.lines, continuation), step.cwd, "workflow step");
    else if (runbook) for (const unit of markdownUnits(content)) scan(file, logicalLines(unit.lines, continuation), ".", "runbook command", undefined, unit.inline ? unit : null);
    else scan(file, logicalLines(/\.(?:ps1|psm1)$/i.test(file) ? withoutPowerShellBlockComments(physical) : physical, continuation), ".", hook ? "git hook" : recipe ? "recipe" : "command");
  }
  return out;
}

// The trunk the merge-base rules compare with: the default branch the repository declares in .rightgit.json, "main" without one.
function trunkRef(repo) {
  let top = repo;
  try { top = gitLookup(["rev-parse", "--show-toplevel"], { cwd: repo }).trim() || repo; } catch { top = repo; }
  const branch = readJson(top, ".rightgit.json")?.defaultBranch;
  return "origin/" + (typeof branch === "string" && /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(branch) && !branch.includes("..") ? branch : "main");
}

const CITES_ISSUE = /#\d+\b|github\.com\/[\w.-]+\/[\w.-]+\/issues\/\d+/;
const CONTRACT_LINE = /^Contract:[ \t]*(\S+?)#(\S.*?)[ \t]*$/m;
const ISSUE_REFS = /((?:[\w.-]+\/)?[\w.-]*)#(\d+)\b/g;
const NOT_CODE = /(?:\.(?:md|mdx|txt|lock|svg|png|jpe?g|gif|ico|webp|pdf)$|(?:^|\/)(?:docs|\.github\/ISSUE_TEMPLATE)\/|(?:^|\/)(?:CHANGELOG|README|LICENSE[^/]*|NOTICE|CODEOWNERS|INDEX)(?:\.[a-z]+)?$|(?:^|\/)(?:pnpm-lock\.yaml|package-lock\.json|Cargo\.lock|Package\.resolved)$)/i;

function pendingCommits(repo, commit, env = process.env) {
  try {
    if (gitLookup(["cat-file", "-t", commit], { cwd: repo }).trim() !== "commit") {
      // A worktree check (right-release doctor) names a tree, not a commit: judge the commits the checkout already holds, as package will.
      commit = gitLookup(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], { cwd: repo }).trim();
      if (!commit) return [];
    }
    const named = String(env.RK_PUSH_BEFORE ?? "").trim();
    let base = null;
    // The previous tip counts only when it is an ancestor: a force-pushed branch (or a pull request's synchronize event,
    // whose `before` is the old head) would otherwise judge every trunk commit between the old base and the new one.
    if (/^[0-9a-f]{40,64}$/.test(named) && !/^0+$/.test(named)) { try { git(["cat-file", "-e", `${named}^{commit}`], { cwd: repo }); git(["merge-base", "--is-ancestor", named, commit], { cwd: repo }); base = named; } catch { base = null; } }
    const trunk = trunkRef(repo);
    let trunkCommit = "";
    try { trunkCommit = git(["rev-parse", "--verify", "--quiet", `${trunk}^{commit}`], { cwd: repo }).trim(); } catch { trunkCommit = ""; }
    if (!base) {
      if (trunkCommit) {
        base = gitLookup(["merge-base", commit, trunkCommit], { cwd: repo }).trim();
      } else {
        // Inside a gate commit copy there is no remote trunk ref: anchor deterministically on the commit's first parent.
        try { base = gitLookup(["rev-parse", `${commit}^1`], { cwd: repo }).trim(); } catch { return [commit]; }
      }
    }
    if (!base) return [];
    // A branch that merged the trunk in brings the trunk's own commits into base..commit; they were judged when they
    // landed (bogusyogi/orthic#36: #2171's merge from main re-flagged c1362c6). Leave them out, but only when the
    // commit is not itself on the trunk (a push to the trunk keeps its whole range) and the trunk resolves.
    let notTrunk = [];
    if (trunkCommit) {
      let onTrunk = false;
      try { git(["merge-base", "--is-ancestor", commit, trunkCommit], { cwd: repo }); onTrunk = true; } catch { onTrunk = false; }
      if (!onTrunk) notTrunk = ["--not", trunkCommit];
    }
    return git(["rev-list", "--no-merges", "--reverse", `${base}..${commit}`, ...notTrunk], { cwd: repo }).split("\n").filter(Boolean);
  } catch { return []; }
}

function issueMissing(ref, repoFallback, env) {
  const owner = String(repoFallback ?? "").split("/")[0];
  const slug = ref.repo.includes("/") ? ref.repo : ref.repo && owner ? `${owner}/${ref.repo}` : ref.repo ? "" : String(repoFallback ?? "");
  if (!slug) return `${ref.repo}#${ref.number}: no repository to look it up in (set GITHUB_REPOSITORY)`;
  const r = spawnSync("gh", ["api", `repos/${slug}/issues/${ref.number}`, "--jq", ".number"], { encoding: "utf8", env: gitEnv(env.GH_TOKEN ? { GH_TOKEN: env.GH_TOKEN } : {}), timeout: 30_000 });
  return !r.error && r.status === 0 && String(r.stdout).trim() === String(ref.number) ? null : `${slug}#${ref.number} could not be read on GitHub (it must exist)`;
}

/** G28 on one commit message: the problems of `message` for a commit that changes `files`. `readContract(path)` returns the text of a file the
 * commit holds, or null. Returns [{ problem, fix }]. */
export function commitMessageProblems({ message, files, readContract }) {
  const out = [];
  const add = (problem, fix) => out.push({ problem, fix });
  if (!CITES_ISSUE.test(message)) { add("cites no issue", "add the issue it serves to the message: `#N` (this repository) or `owner/repo#N`; file the issue first if none exists"); }
  // Each citation rule is judged on its own: a code commit that lacks the issue AND the contract line reports both in one pass.
  if (!files.some((f) => !NOT_CODE.test(f))) return out;
  const cite = CONTRACT_LINE.exec(message);
  if (!cite) { add("changes code or behaviour but has no `Contract: <file>#<section>` line", "add a line `Contract: docs/<CONTRACT>.md#<clause id or heading>` naming the contract section the change serves"); return out; }
  const text = readContract(cite[1]);
  const section = cite[2];
  const slug = (h) => h.toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, "").trim().replace(/\s+/g, "-");
  const found = text !== null && (text.includes(`[${section}]`) || text.split("\n").some((l) => /^#{1,6}\s/.test(l) && (slug(l.replace(/^#{1,6}\s+/, "")) === section.toLowerCase() || l.replace(/^#{1,6}\s+/, "").trim() === section)));
  if (text === null) add(`cites the contract file ${cite[1]}, which that commit does not hold`, "name a contract file of the repository");
  else if (!found) add(`cites ${cite[1]}#${section}, but that file has no clause [${section}] or heading of that name`, "name an existing clause id (as written in brackets, e.g. GC-A07) or heading of the contract file");
  return out;
}

/** [{ sha, message, files }] of the commits, in their order, from one `git log` and one `git diff-tree`: the same message and changed
 * paths `git log -1 --format=%B` and `git diff-tree -r --root` give one commit at a time. Output that does not parse is an error. */
function readCommits(repo, shas) {
  if (!shas.length) return [];
  const records = git(["log", "--no-show-signature", "--no-walk=unsorted", "--stdin", "-z", "--format=%H%n%B"], { cwd: repo, input: `${shas.join("\n")}\n` }).split("\0");
  if (records.length !== shas.length + 1) throw new Error(`git log answered ${records.length - 1} of ${shas.length} commits`);
  const commits = shas.map((sha, i) => {
    const eol = records[i].indexOf("\n");
    return { sha, oid: records[i].slice(0, eol), message: `${records[i].slice(eol + 1)}\n`, files: [] };
  });
  const byOid = new Map(commits.map((c) => [c.oid, c]));
  // Each commit that changes something is "" NUL id NUL "\n" first-path NUL path NUL ...; a path is never empty, so "" starts a commit.
  const tokens = git(["diff-tree", "--stdin", "-r", "--root", "--name-only", "-z", "--format=%x00%H"], { cwd: repo, input: `${commits.map((c) => c.oid).join("\n")}\n` }).split("\0");
  let current = null, first = false;
  for (let i = 0; i < tokens.length; i++) {
    let token = tokens[i];
    if (token === "") {
      const oid = tokens[++i];
      if (oid === undefined) break;
      current = byOid.get(oid);
      if (!current) throw new Error(`unexpected git diff-tree output: ${JSON.stringify(oid.slice(0, 120))}`);
      first = true;
      continue;
    }
    if (!current || (first && !token.startsWith("\n"))) throw new Error(`unexpected git diff-tree output: ${JSON.stringify(token.slice(0, 120))}`);
    if (first) token = token.slice(1);
    first = false;
    current.files.push(token);
  }
  return commits;
}
function commitCitations({ repo, commit, env = process.env }) {
  const out = [];
  const verify = env.RK_VERIFY_ISSUES === "1";
  const commits = readCommits(repo, pendingCommits(repo, commit, env));
  // Only a code commit with a contract line reads that file (commitMessageProblems); all of them are read at once.
  const contracts = readObjects(repo, commits.flatMap(({ sha, message, files }) => {
    const cite = CONTRACT_LINE.exec(message);
    return cite && files.some((f) => !NOT_CODE.test(f)) ? [`${sha}:${cite[1]}`] : [];
  }));
  for (const { sha, message, files } of commits) {
    const subject = message.split("\n", 1)[0].slice(0, 90);
    const add = (problem, fix) => out.push({ problem: `commit ${sha.slice(0, 12)} (${subject}) ${problem}`, fix });
    const readContract = (file) => {
      const object = contracts.get(`${sha}:${file}`);
      if (!object) return null;
      if (object.type === "blob") return object.bytes.toString("utf8");
      try { return git(["cat-file", "-p", `${sha}:${file}`], { cwd: repo }); } catch { return null; }
    };
    const problems = commitMessageProblems({ message, files, readContract });
    for (const p of problems) add(p.problem, p.fix);
    if (!verify || !CITES_ISSUE.test(message)) continue;
    for (const ref of [...message.matchAll(ISSUE_REFS)].map((m) => ({ repo: m[1], number: m[2] }))) { const why = issueMissing(ref, env.GITHUB_REPOSITORY, env); if (why) add(`cites an issue that does not resolve: ${why}`, "cite an existing issue of the owning repository"); }
  }
  return out;
}

const SCRATCH_SCOPE = /(^|\/)scripts\/|^packages\/release\/|^ci\//;
const SCRATCH_FIXTURES = /^ci\/consumers\//;
const SCRATCH_SCRIPT = /\.(?:sh|bash|zsh|ps1|psm1|bat|cmd|mjs|cjs|js|py)$/i;
const gitVerb = (verb) => new RegExp(`(?:["']git["']\\s*,\\s*\\[[^\\]\\n]*["']${verb}["']|\\bgit\\s*\\([^\\n]*?["']${verb}["']|(?:^|[\\s;&|(])git\\s+(?:-\\S+\\s+)*${verb}\\b)`);
const SCRATCH_CLONE = gitVerb("clone");
const SCRATCH_ARCHIVE = gitVerb("archive");
const SCRATCH_WORKTREE = /(?:["']git["']\s*,\s*\[[^\]\n]*["']worktree["']\s*,\s*["']add["']|\bgit\s*\([^\n]*?["']worktree["']\s*,\s*["']add["']|(?:^|[\s;&|(])git\s+(?:-\S+\s+)*worktree\s+add\b)/;
const SCRATCH_OUTSIDE = new RegExp(`checkout-${"index"}\\b[^\\n]*--${"prefix"}|--work-tree[^\\n]*["'\\s]checkout["'\\s]|["']checkout["'][^\\n]*--work-tree`);
const SCRATCH_BUILD = /["'](?:cargo|pnpm|npm|xcodebuild|swift|tauri)["']\s*,\s*\[[^\]\n]*["'](?:build|test|install|check|clippy|run|pack)["']|\b(?:cargo|pnpm|npm)\s+(?:build|test|install|check|clippy|run)\b/;
const codeLine = (line) => (/^\s*(?:\/\/|#|\*|\/\*)/.test(line) ? "" : line.replace(/\s\/\/\s.*$/, ""));
const SCRATCH_FIX = "build in the primary checkout through the gate (one warm build per app per host); if the file is the gate's own export, add it to scratchCheckoutAllowlist in ci/gate.config.json with its issue link and reason";

function scratchCheckout({ root, files }) {
  const out = [];
  const allowed = new Set();
  const list = readJson(root, "ci/gate.config.json")?.scratchCheckoutAllowlist;
  if (list !== undefined) {
    if (!Array.isArray(list)) out.push({ file: "ci/gate.config.json", subject: "allowlist", problem: "ci/gate.config.json scratchCheckoutAllowlist must be a list of { file, issue, reason }", fix: 'write [{ "file": "<path>", "issue": "<owner/repo#N>", "reason": "<why>" }]' });
    else list.forEach((entry, i) => {
      const ok = entry && typeof entry === "object" && typeof entry.file === "string" && entry.file && typeof entry.issue === "string" && ISSUE_LINK.test(entry.issue) && typeof entry.reason === "string" && entry.reason.trim();
      if (ok) allowed.add(entry.file);
      else out.push({ file: "ci/gate.config.json", subject: `allowlist[${i}]`, problem: `ci/gate.config.json scratchCheckoutAllowlist[${i}] needs a file, an issue link (#N, owner/repo#N or a GitHub issue URL) and a non-empty reason`, fix: "give the entry its issue link and reason, or remove it" });
    });
  }
  for (const file of files) {
    if (!scanned(file) || !SCRATCH_SCOPE.test(file) || SCRATCH_FIXTURES.test(file) || !SCRATCH_SCRIPT.test(file) || allowed.has(file)) continue;
    const text = readText(root, file);
    if (text === null) continue;
    const lines = text.split("\n").map(codeLine);
    const hit = (re) => lines.findIndex((l) => re.test(l)) + 1;
    const report = (kind, line, what) => out.push({ file, subject: kind, problem: `${file}:${line} ${what}`, fix: SCRATCH_FIX });
    let at;
    if ((at = hit(SCRATCH_CLONE))) report("git-clone", at, "runs `git clone`: a clone is a cold, separate checkout (Adrian: no clone, worktree or branch for a build; primary checkout, warm cache)");
    if ((at = hit(SCRATCH_WORKTREE))) report("git-worktree", at, "runs `git worktree add`: a worktree is a second checkout (Adrian: no clone, worktree or branch for a build)");
    if ((at = hit(SCRATCH_OUTSIDE))) report("git-checkout-outside", at, "checks files out into a path outside the repository (an index checkout with a prefix directory, or a separate --work-tree)");
    if ((at = hit(SCRATCH_ARCHIVE)) && hit(SCRATCH_BUILD)) report("git-archive-then-build", at, `runs \`git archive\` and, in the same file (line ${hit(SCRATCH_BUILD)}), a build, test, install, check, clippy, run or pack command: the extracted tree is built cold`);
  }
  return out;
}

export const FIRST_PARTY_TRUST_POLICY_EXCLUDE = "@rightkit/*";

function yamlTopList(text, key) {
  const lines = String(text ?? "").split(/\r?\n/);
  const keyed = new RegExp(`^${key}\\s*:`);
  const at = lines.findIndex((l) => keyed.test(l));
  if (at < 0) return null;
  const unquote = (s) => { const t = s.trim().replace(/\s+#.*$/, ""); const m = /^(["'])(.*)\1$/.exec(t); return m ? m[2] : t; };
  const rest = lines[at].slice(lines[at].indexOf(":") + 1).replace(/\s+#.*$/, "").trim();
  const items = [];
  if (rest.startsWith("[")) {
    let flow = rest;
    for (let i = at + 1; !flow.includes("]") && i < lines.length; i++) flow += ` ${lines[i].trim()}`;
    const end = flow.indexOf("]");
    for (const item of flow.slice(1, end < 0 ? undefined : end).split(",")) if (unquote(item)) items.push({ value: unquote(item), line: at + 1 });
    return items;
  }
  for (let i = at + 1; i < lines.length; i++) {
    if (!lines[i].trim() || /^\s*#/.test(lines[i])) continue;
    const m = /^\s*-\s+(.*)$/.exec(lines[i]);
    if (!m) break;
    if (unquote(m[1])) items.push({ value: unquote(m[1]), line: i + 1 });
  }
  return items;
}

function trustPolicyExclude({ root, files }) {
  const out = [];
  for (const file of files) {
    if (!scanned(file)) continue;
    let items = null;
    if (/(^|\/)pnpm-workspace\.ya?ml$/.test(file)) items = yamlTopList(readText(root, file), "trustPolicyExclude");
    else if (/(^|\/)package\.json$/.test(file)) { const v = readJson(root, file)?.pnpm?.trustPolicyExclude; items = Array.isArray(v) ? v.filter((x) => typeof x === "string").map((value) => ({ value, line: 1 })) : null; }
    if (!items) continue;
    let sanctioned = 0;
    for (const { value, line } of items) {
      if (!/^\s*@rightkit/.test(value)) continue;
      if (value.trim() === FIRST_PARTY_TRUST_POLICY_EXCLUDE && ++sanctioned === 1) continue;
      const again = value.trim() === FIRST_PARTY_TRUST_POLICY_EXCLUDE;
      out.push({ file, subject: `${again ? "repeat:" : ""}${value.trim().slice(0, 100)}`, problem: `${file}:${line} trustPolicyExclude entry ${JSON.stringify(value)} ${again ? "repeats the sanctioned selector" : `is not the sanctioned form "${FIRST_PARTY_TRUST_POLICY_EXCLUDE}"`}: a per-version or per-name entry for an owned package is refused (rightkit#1476; owned packages carry no provenance requirement, rightkit#1472)`, fix: `replace every @rightkit entry of trustPolicyExclude with the single generated selector ${JSON.stringify(FIRST_PARTY_TRUST_POLICY_EXCLUDE)} (scripts/ci/npm-recipe-consumer.mjs writes it)` });
    }
  }
  return out;
}

function qaStashIgnored({ root, files }) {
  const out = [];
  const configDirs = new Set(configFiles(files).map(dirOf));
  for (const file of files.filter((f) => /(^|\/)rightkit-qa\.toml$/.test(f) && scanned(f) && configDirs.has(dirOf(f)))) {
    const dir = dirOf(file);
    const text = readText(root, file) ?? "";
    const pointer = /^\s*pointer_file\s*=\s*"([^"]+)"/m.exec(text)?.[1] ?? ".rightkit-qa-app-binary";
    const under = (name) => (dir === "." ? name : `${dir}/${name}`);
    const wanted = [[under(".rightkit-qa-bin/host/app"), under(".rightkit-qa-bin/")], [under(pointer), under(pointer)]];
    let ignored;
    try { ignored = neutralIgnored({ dir: root, paths: wanted.map(([probe]) => probe) }); } catch { continue; }
    for (const [probe, line] of wanted) {
      if (ignored.has(probe)) continue;
      out.push({ file, subject: line, problem: `${line} is not ignored by the commit's own ignore rules; the QA runner writes it under the app root during installed QA, so the snapshot stops being the commit's tree and qualification fails after the package stage`, fix: `add "${line}" to the commit's .gitignore` });
    }
  }
  return out;
}

const waiverFiles = (files) => files.filter((f) => scanned(f) && waiverKindOf(f));
function waiverAnchor(repo, commit) {
  const trunk = trunkRef(repo);
  try {
    const tip = gitLookup(["cat-file", "-t", commit], { cwd: repo }).trim() === "commit" ? commit : git(["rev-parse", "HEAD"], { cwd: repo }).trim();
    let trunkCommit = "";
    try { trunkCommit = git(["rev-parse", "--verify", "--quiet", `${trunk}^{commit}`], { cwd: repo }).trim(); } catch { trunkCommit = ""; }
    if (!trunkCommit) {
      // Gate commit copies hold the commit, its history and tags, with no remote trunk ref.
      // Anchor deterministically on the commit's first parent so cache identity depends only on the commit.
      try {
        return { anchor: gitLookup(["rev-parse", tip + "^1"], { cwd: repo }).trim(), trunk, how: "its first parent (no " + trunk + " ref in this copy)" };
      } catch {
        return { anchor: null, trunk, why: "no " + trunk + " ref in this copy and the commit has no parent" };
      }
    }
    const base = gitLookup(["merge-base", tip, trunkCommit], { cwd: repo }).trim();
    if (!base) return { anchor: null, trunk, why: "git merge-base with " + trunk + " printed nothing" };
    if (base !== tip) return { anchor: base, trunk, how: "the merge-base with " + trunk };
    try { return { anchor: gitLookup(["rev-parse", tip + "^1"], { cwd: repo }).trim(), trunk, how: "its first parent (the commit is already on " + trunk + ")" }; } catch { return { anchor: null, trunk, why: "the commit is on " + trunk + " and has no parent" }; }
  } catch (error) { return { anchor: null, trunk, why: String(error.message).split("\n")[0] }; }
}
function lintWaiversAdded({ root, commit, files, repo, sourceBase = null }) {
  const at = sourceBase ? { anchor: sourceBase, how: "the selected source base" } : waiverAnchor(repo, commit);
  if (!at.anchor) return [{ subject: "anchor", problem: "cannot tell which lint waivers this commit adds: " + at.why, fix: "fetch " + at.trunk + " into this repository, then check again" }];
  const out = [];
  // A file the commit does not change since the anchor holds the same waivers as at the anchor, so only changed files are compared: one git diff
  // instead of a git cat-file process per waiver-bearing file (35.7 s on RightKit, rightkit#2053, GC-A27). The changed ones are read in one batch.
  let changed = null;
  try { changed = new Set(git(["diff", "--name-only", "-z", "--no-renames", at.anchor, commit ?? "HEAD", "--"], { cwd: repo }).split("\0").filter(Boolean)); } catch { changed = null; }
  const held = [];
  for (const file of waiverFiles(files)) {
    if (changed && !changed.has(file)) continue;
    const now = waiversIn(readText(root, file) ?? "", waiverKindOf(file));
    if (now.length) held.push({ file, now });
  }
  const anchored = readObjects(repo, held.map(({ file }) => at.anchor + ":" + file));
  for (const { file, now } of held) {
    const object = anchored.get(at.anchor + ":" + file);
    let before = 0;
    if (object?.type === "blob") { try { before = waiversIn(object.bytes.toString("utf8"), waiverKindOf(file)).length; } catch { before = 0; } }
    if (now.length > before) out.push({ file, subject: file, problem: file + " holds " + now.length + " lint waiver(s), " + before + " at " + at.anchor.slice(0, 12) + " (" + at.how + "): " + (now.length - before) + " added (" + now.map((w) => "line " + w.line + ": " + w.reason).join("; ") + ")", fix: "remove the added waiver and fix what the lint points at; existing waivers are cleaned up by the repository's own chat and none may be added meanwhile" });
  }
  return out;
}

// G33 (rightkit#2087): the sidecars block of a committed right-release.config.json is judged in Class A by the validator stage-sidecar runs at
// compile, so a config it refuses (playright 61ea127: "profiles is not allowed", GC-A15) fails before Class B instead of after ~320 s of it.
// A .mjs config is not evaluated here (it would run app code); only JSON configs are read.
function sidecarConfig({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => /(^|\/)right-release\.config\.json$/.test(f) && scanned(f))) {
    const config = readJson(root, file);
    if (!config || config.sidecars === undefined) continue;
    try { validateSidecarManifest(config.sidecars, { target: "x86_64-pc-windows-msvc" }); }
    catch (error) {
      const message = String(error?.message ?? error).split("\n").slice(0, 6).join("; ");
      out.push({ file, subject: "sidecars", problem: `${file}: sidecars is refused by stage-sidecar at compile: ${message}`, fix: "fix the sidecars block of the release config (packages/release/stage-sidecar.mjs validateSidecarManifest names each rule)" });
    }
  }
  return out;
}

// The Gate supplies the selected commit's file list. Scan it once for all seven rules.
// Apply to desktop app repositories, including nested manifests, never the shared toolkit.
function journeyEnforcement({ root, files, repo }) {
  const manifests = files.filter((file) => /(?:^|\/)(?:journeys\.toml|rightkit-qa\.toml)$/.test(file));
  // A release config with no journey manifest still names an app. With no manifest there is no journey scope, so only the
  // zero-hit literal rule runs, on the native host sources where a debugging port is switched on.
  const configs = manifests.length ? [] : files.filter((file) => /(?:^|\/)right-release\.config\.(?:mjs|json)$/.test(file));
  if (!manifests.length && !configs.length) return [];
  const toolkit = rightkitCheckout();
  if (toolkit && sameDirectory(repo, toolkit)) return [];
  const roots = [...manifests, ...configs].map((file) => path.posix.dirname(file));
  const selected = files.filter((file) => roots.some((dir) => dir === "." || file.startsWith(dir + "/")) && (manifests.length || /\.(?:rs|swift|kt)$|(?:^|\/)tauri[^/]*\.conf\.json$/.test(file)));
  const scan = scanSnapshotEnforcement({ root, files: selected, mode: "blocking", appOwned: true });
  if (!manifests.length) scan.findings = scan.findings.filter((finding) => finding.id === "EN4");
  return [
    ...scan.findings.map(({ id, path: file, detail }) => ({ file, problem: id + " " + file + ": " + detail, fix: EN_RULES.find((rule) => rule.id === id).fix })),
    ...scan.unreadable.map((file) => ({ file, problem: "EN2–EN7 could not read " + file, fix: "make the listed file readable in the selected commit" })),
  ];
}

// GC-A15 "one build": no [profile.<name>] table besides release. Every app root (a directory with a release config) is
// judged; RightKit's own repository also has each of its crates judged, as each crate is its own workspace.
// The retired release-iterate table is reported under its own rule, and it is a table besides release all the same.
const forbiddenProfileTables = (dir) => scanCargoProfileContract(dir, { sources: false }).filter((f) => (f.rule === "profile-extra" && /^\[profile\.[^\]]+\] is not allowed/.test(f.message))
  || (f.rule === "retired-profile" && /^\[profile\.[^\]]+\] is retired/.test(f.message)));
function cargoProfileExtra({ root, files }) {
  const dirs = new Set(files.filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).map((f) => path.posix.dirname(f)));
  if (files.includes(RIGHTKIT_IDENTITY_FILE) && isRightKitIdentity(readText(root, RIGHTKIT_IDENTITY_FILE))) {
    for (const f of files) if (/^crates\/[^/]+\/Cargo\.toml$/.test(f)) dirs.add(path.posix.dirname(f));
  }
  const found = new Map();
  for (const dir of [...dirs].sort()) {
    for (const f of forbiddenProfileTables(path.join(root, ...(dir === "." ? [] : dir.split("/"))))) {
      const file = path.posix.join(dir, f.file);
      found.set(`${file}\n${f.message}`, { file, subject: f.message, problem: `${file}: ${f.message}`, fix: `delete the table from ${file}` });
    }
  }
  return [...found.values()];
}

export const RULES = Object.freeze([
  { id: "journey-enforcement", gap: "EN2–EN7", run: journeyEnforcement },
  { id: "lint-waiver-added", gap: "G30", run: lintWaiversAdded },
  { id: "sidecar-config", gap: "G33", run: sidecarConfig },
  { id: "eol-policy", gap: "G04", run: eolPolicy },
  { id: "cargo-profile-extra", gap: "GC-A15", run: cargoProfileExtra },
  { id: "qa-stash-ignored", gap: "G29", run: qaStashIgnored },
  { id: "file-url", gap: "G12", run: fileUrls },
  { id: "retired-alias", gap: "P11", run: retiredAlias },
  { id: "qa-platform", gap: "G13", run: qaPlatform },
  { id: "test-harness", gap: "G14", run: testHarness },
  { id: "scenario-skip", gap: "G15", run: scenarioSkip },
  { id: "release-config", gap: "G16", run: releaseConfig },
  { id: "skip-checks", gap: "G17", run: skipChecks },
  { id: "qa-dev-server", gap: "G18", run: qaDevServer },
  { id: "ffmpeg-release-escape", gap: "G19", run: ffmpegReleaseEscape },
  { id: "switches-inventory", gap: "G20", run: switchesInventory },
  { id: "source-switch-inventory", gap: "G31", run: sourceSwitchInventory },
  { id: "speech-link", gap: "G21", run: speechLink },
  { id: "e2e-under-cargo-test", gap: "G22", run: e2eUnderCargoTest },
  { id: "scratch-checkout", gap: "G23", run: scratchCheckout },
  { id: "trust-policy-exclude", gap: "G24", run: trustPolicyExclude },
  { id: "commit-citations", gap: "G28", run: ({ repo, commit }) => commitCitations({ repo, commit }) },
  { id: "suite-key-literal", gap: "C3-04", run: ({ root, files }) => suiteKeyLiteral(root, files) },
  { id: "suite-updater-key", gap: "C3-14", run: ({ root, files }) => suiteUpdaterKey(root, files) },
  { id: "engine-record-store", gap: "C3-05", run: ({ root, files }) => engineRecordStore(root, files) },
  ...EARLY_CHECK_RULES,
  ...SHELL_CONTRACT_RULES,
  ...CONSUMER_CONTRACT_RULES,
  ...CONSUMER_INPUT_RULES,
  ...CONSUMER_SOURCE_RULES,
  ...LEGION_SEMANTIC_RULES,
  ...CONSUMER_POLICY_RULES,
  ...SOURCE_CLOSURE_RULES,
  ...OWNERSHIP_CLASS_RULES,
]);


// GC-A15 "one build": a rule that reads only committed files, commits, lockfiles or config runs in preflight, doctor, check, build, package and ship alike, so no static
// violation can pass one and fail a later one. Only a rule that must open a built thing is deferred, and it must say which: `requiresArtifact`. No rule does today;
// an entry here is the one way to put a rule at the release tier, and the reflection test in aggregate-static-findings.test.mjs fails on any other.
export const ARTIFACT_KINDS = Object.freeze(["unsigned-app", "signed-bundle", "installed-app"]);
export const REQUIRES_ARTIFACT = Object.freeze({});
export const TIERS = Object.freeze(["compile", "release"]);
export const COMPILE_TIER_IDS = Object.freeze(new Set(RULES.filter((rule) => !Object.hasOwn(REQUIRES_ARTIFACT, rule.id)).map((rule) => rule.id)));
export const tierOf = (rule) => (COMPILE_TIER_IDS.has(rule.id) ? "compile" : "release");
export function rulesForTier(tier, rules = RULES) {
  if (!TIERS.includes(tier)) throw new Error(`tier must be compile or release, not ${JSON.stringify(tier)}`);
  return tier === "release" ? rules : rules.filter((rule) => tierOf(rule) === "compile");
}

export function exportTarget(dest, rel) {
  const parts = rel.split("/");
  const unsafe = !rel || rel.startsWith("/") || rel.includes("\0") || parts.some((s) => s === "" || s === "." || s === ".." || s.toLowerCase() === ".git")
    || (process.platform === "win32" && /[\\:]/.test(rel));
  if (unsafe) throw new Error(`refusing to export the unsafe path ${JSON.stringify(rel)}`);
  return path.join(dest, ...parts);
}

const BATCH_BYTES = 64 * 1024 * 1024;

export function exportCommit(repo, commit, dest, { batchBytes = BATCH_BYTES } = {}) {
  const entries = git(["ls-tree", "-r", "-z", "-l", commit], { cwd: repo }).split("\0").filter(Boolean).map((record) => {
    const tab = record.indexOf("\t");
    const m = /^(\d+) (\w+) ([0-9a-f]{40,64}) +(\d+|-)$/.exec(record.slice(0, Math.max(0, tab)));
    if (!m) throw new Error(`unexpected git ls-tree output: ${JSON.stringify(record.slice(0, 120))}`);
    return { mode: m[1], type: m[2], oid: m[3], size: m[4] === "-" ? 0 : Number(m[4]), path: record.slice(tab + 1) };
  });
  fs.mkdirSync(dest, { recursive: true });
  const blobs = new Map();
  for (const entry of entries) {
    const target = exportTarget(dest, entry.path);
    if (entry.type === "commit") { fs.mkdirSync(target, { recursive: true }); continue; }
    if (entry.type !== "blob") throw new Error(`unexpected ${entry.type} ${JSON.stringify(entry.path)} in the tree`);
    if (!blobs.has(entry.oid)) blobs.set(entry.oid, { size: entry.size, targets: [] });
    blobs.get(entry.oid).targets.push({ target, mode: entry.mode === "100755" && process.platform !== "win32" ? 0o755 : 0o644 });
  }
  const oids = [...blobs.keys()];
  for (let from = 0; from < oids.length;) {
    let to = from, bytes = 0;
    while (to < oids.length && (to === from || bytes + blobs.get(oids[to]).size <= batchBytes)) bytes += blobs.get(oids[to++]).size;
    const batch = oids.slice(from, to);
    from = to;
    const out = git(["cat-file", "--batch"], { cwd: repo, input: Buffer.from(`${batch.join("\n")}\n`), encoding: "buffer", maxBuffer: bytes + batch.length * 128 + 1024 * 1024 });
    let at = 0;
    for (const oid of batch) {
      const eol = out.indexOf(10, at);
      const header = eol < 0 ? "" : out.toString("latin1", at, eol);
      const m = /^([0-9a-f]+) blob (\d+)$/.exec(header);
      if (!m || m[1] !== oid) throw new Error(`git cat-file did not return blob ${oid}: ${JSON.stringify(header.slice(0, 120))}`);
      const end = eol + 1 + Number(m[2]);
      const body = out.subarray(eol + 1, end);
      at = end + 1;
      for (const { target, mode } of blobs.get(oid).targets) {
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.writeFileSync(target, body, { mode });
      }
    }
  }
  return entries.map((entry) => entry.path);
}

export function listCommitFiles(repo, commit) {
  return git(["ls-tree", "-r", "-z", "--name-only", commit], { cwd: repo }).split("\0").filter(Boolean);
}

export function exportWorktree(repo, dest) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-check-index-"));
  try {
    const env = gitEnv({ GIT_INDEX_FILE: path.join(scratch, "index") });
    const run = (args) => git(args, { cwd: repo, env, maxBuffer: 64 * 1024 * 1024 }).trim();
    run(["read-tree", "HEAD"]);
    run(["add", "-A"]);
    const tree = run(["write-tree"]);
    return { tree, files: exportCommit(repo, tree, dest) };
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
}

export function hasNoCommit(repo) {
  const head = spawnSync("git", ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], { cwd: repo, env: gitEnv(), encoding: "utf8" });
  if (head.error || head.status === 0) return false;
  const branch = spawnSync("git", ["symbolic-ref", "--quiet", "HEAD"], { cwd: repo, env: gitEnv(), encoding: "utf8" });
  return !branch.error && branch.status === 0;
}

export function resolveCommit(repo, rev) {
  if (String(rev).startsWith("-")) throw new Error(`${JSON.stringify(rev)} is not a revision`);
  const resolved = git(["rev-parse", "--verify", "--end-of-options", String(rev)], { cwd: repo }).trim();
  const object = git(["rev-parse", "--verify", `${resolved}^{}`], { cwd: repo }).trim();
  const type = git(["cat-file", "-t", object], { cwd: repo }).trim();
  if (type !== "commit" && type !== "tree") throw new Error(`${JSON.stringify(rev)} is not a commit or tree (got ${type})`);
  return object;
}

export function runRules(input) { return withKeptReads(() => runRulesOnce(input)); }
function runRulesOnce({ root, commit, files, repo = process.cwd(), only = null, rules = RULES, now = new Date(), tier = null, releaseApps = null }) {
  const failures = [];
  const timings = [];
  for (const rule of rules) {
    if (only && !only.includes(rule.id)) continue;
    const started = Date.now();
    let found;
    try { found = rule.run({ root, commit, files, repo, now, tier, releaseApps }); }
    catch (error) { found = [{ problem: `the rule itself failed: ${error.message}` }]; }
    timings.push({ rule: rule.id, ms: Date.now() - started, failures: found.length });
    for (const f of found) failures.push({ rule: rule.id, gap: rule.gap, ...f, ...(f.file && f.subject !== undefined ? { identity: `${rule.id}|${f.file}|${f.subject}` } : {}) });
  }
  return { failures, timings };
}

export const APP_BASELINE_FILE = ".rightkit/app-check-baseline.json";
export const CENTRAL_BASELINE_FILE = "ci/app-check-baseline.json";

export function baselineKnownEntries(text, repoKey) {
  if (text === null) return [];
  const known = JSON.parse(text)?.known;
  const entryOk = (e) => typeof e === "string" || (e && typeof e === "object" && !Array.isArray(e) && typeof e.id === "string" && (e.issue === undefined || typeof e.issue === "string") && (e.approvedBy === undefined || typeof e.approvedBy === "string"));
  if (!known || typeof known !== "object" || Array.isArray(known) || !Object.values(known).every((v) => Array.isArray(v) && v.every(entryOk))) throw new Error('expected { "known": { "<repo>": ["<identity>" | { "id": "<identity>", "issue": "<repo#number>", "approvedBy": "<person>" }, ...] } }');
  return (known[repoKey] ?? []).map((e) => (typeof e === "string" ? { id: e } : { id: e.id, issue: e.issue, approvedBy: e.approvedBy }));
}

export const baselineKnown = (text, repoKey) => baselineKnownEntries(text, repoKey).map((e) => e.id);

const ISSUE_LINK = /#\d+\b|github\.com\/[\w.-]+\/[\w.-]+\/(?:issues|pull)\/\d+/;
const AGENT_APPROVER = /^\s*(?:claude|codex|legion|agent|ai|bot|orchestrator|oracle|sage|alchemist|gpt|assistant|copilot)\b/i;
export const BASELINE_GROWTH_RULE = "a baseline entry added since the merge-base with origin/main needs approvedBy (the person who approved the silence, never an agent) and an issue link (#N, owner/repo#N or a GitHub issue URL)";

export function baselineAtMergeBase(dir, rev, file) {
  try {
    const tip = gitLookup(["cat-file", "-t", rev], { cwd: dir }).trim() === "commit" ? rev : "HEAD";
    const anchor = gitLookup(["merge-base", tip, trunkRef(dir)], { cwd: dir }).trim();
    if (!anchor) return { anchor: null, why: "git merge-base printed nothing" };
    let text = null;
    try { text = git(["cat-file", "blob", `${anchor}:${file}`], { cwd: dir }); } catch { text = null; }
    return { anchor, text };
  } catch (error) { return { anchor: null, why: error.message.split("\n")[0] }; }
}

function baselineIdsOf(text, { repoKey, app }) {
  if (text === null) return new Set();
  try {
    const known = JSON.parse(text)?.known;
    if (app) return new Set(Array.isArray(known) ? known.map((e) => e?.id).filter((id) => typeof id === "string") : []);
    return new Set(baselineKnownEntries(text, repoKey).map((e) => e.id));
  } catch { return new Set(); }
}

export function baselineGrowth(entries, beforeText, { repoKey, app }) {
  const before = baselineIdsOf(beforeText, { repoKey, app });
  const out = [];
  for (const entry of entries) {
    if (before.has(entry.id)) continue;
    const missing = [];
    if (typeof entry.approvedBy !== "string" || !entry.approvedBy.trim()) missing.push("approvedBy");
    else if (AGENT_APPROVER.test(entry.approvedBy)) missing.push(`approvedBy (${JSON.stringify(entry.approvedBy)} is an agent, not a person)`);
    if (typeof entry.issue !== "string" || !ISSUE_LINK.test(entry.issue)) missing.push("an issue link");
    if (missing.length) out.push({ id: entry.id, problem: `needs ${missing.join(" and ")}` });
  }
  return out;
}

export const APP_BASELINE_MAX_DAYS = 90;
const APP_BASELINE_EXPIRY_RULE = `an app baseline entry is tolerated for at most ${APP_BASELINE_MAX_DAYS} days after its added date`;
export const APP_BASELINE_RULE = `an app baseline entry needs a non-empty issue, an added date and a sunset date (YYYY-MM-DD, UTC); added is not later than today, and sunset is not before added and at most ${APP_BASELINE_MAX_DAYS} days after it`;

const DAY_MS = 24 * 60 * 60 * 1000;
const realDate = (text) => {
  if (typeof text !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(text)) return null;
  const date = new Date(`${text}T00:00:00Z`);
  return Number.isNaN(date.getTime()) || date.toISOString().slice(0, 10) !== text ? null : text;
};
export const addDays = (text, days) => new Date(Date.parse(`${text}T00:00:00Z`) + days * DAY_MS).toISOString().slice(0, 10);

export function appBaselineEntries(text, { today = new Date().toISOString().slice(0, 10) } = {}) {
  const data = JSON.parse(text);
  if (data?.schema !== 1 || !Array.isArray(data.known)) throw new Error('expected { "schema": 1, "known": [{ "id": "<identity>", "issue": "<repo#number>", "added": "YYYY-MM-DD", "sunset": "YYYY-MM-DD" }, ...] }');
  const seen = new Set();
  return data.known.map((entry, i) => {
    const at = `known[${i}]`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) throw new Error(`${at} must be an object with id, issue, added and sunset`);
    if (typeof entry.id !== "string" || !entry.id) throw new Error(`${at}.id must be a finding identity`);
    if (typeof entry.issue !== "string" || !entry.issue.trim()) throw new Error(`${at}.issue must name the issue that tracks ${entry.id}; ${APP_BASELINE_RULE}`);
    const added = realDate(entry.added);
    if (!added) throw new Error(`${at}.added must be the date the entry was added, YYYY-MM-DD; ${APP_BASELINE_RULE}`);
    if (added > today) throw new Error(`${at}.added ${added} is later than today (${today}, UTC); ${APP_BASELINE_RULE}`);
    const sunset = realDate(entry.sunset);
    if (!sunset) throw new Error(`${at}.sunset must be a date, YYYY-MM-DD; ${APP_BASELINE_RULE}`);
    if (sunset < added) throw new Error(`${at}.sunset ${sunset} is before added ${added}; ${APP_BASELINE_RULE}`);
    const latest = addDays(added, APP_BASELINE_MAX_DAYS);
    if (sunset > latest) throw new Error(`${at}.sunset ${sunset} is more than ${APP_BASELINE_MAX_DAYS} days after added ${added} (the latest is ${latest}); ${APP_BASELINE_RULE}`);
    if (entry.approvedBy !== undefined && typeof entry.approvedBy !== "string") throw new Error(`${at}.approvedBy must be the name of the person who approved ${entry.id}`);
    if (seen.has(entry.id)) throw new Error(`${at} repeats ${entry.id}`);
    seen.add(entry.id);
    return { id: entry.id, issue: entry.issue, added, sunset, ...(entry.approvedBy !== undefined ? { approvedBy: entry.approvedBy } : {}) };
  });
}

export function applyBaseline(findings, known, rules = null) {
  const listed = new Set(known);
  const present = new Set(findings.map((f) => f.identity).filter(Boolean));
  return {
    fresh: findings.filter((f) => !(f.identity && listed.has(f.identity))),
    known: findings.filter((f) => f.identity && listed.has(f.identity)),
    stale: [...listed].filter((id) => !present.has(id) && (!rules || rules.includes(id.split("|")[0]))).sort(),
  };
}

const sameDirectory = (a, b) => { try { return fs.realpathSync(a) === fs.realpathSync(b); } catch { return path.resolve(a) === path.resolve(b); } };

export function rightkitCheckout(here = HERE) {
  const root = path.resolve(here, "..", "..");
  const inPackages = path.basename(here) === "release" && path.basename(path.dirname(here)) === "packages";
  return inPackages && fs.existsSync(path.join(root, "scripts", "preflight.mjs")) && fs.existsSync(path.join(root, CENTRAL_BASELINE_FILE)) ? root : null;
}

function loadBaseline({ explicit, root, central, repoKey, today }) {
  let file = explicit ? path.resolve(explicit) : null;
  try {
    let text = null;
    let fromApp = false;
    if (file) text = fs.readFileSync(file, "utf8");
    else if ((text = readText(root, APP_BASELINE_FILE)) !== null) { file = APP_BASELINE_FILE; fromApp = true; }
    else if (central) {
      file = path.join(central, CENTRAL_BASELINE_FILE);
      try { text = fs.readFileSync(file, "utf8"); } catch (e) { if (e.code !== "ENOENT") throw e; }
    }
    if (fromApp || (text !== null && Array.isArray(JSON.parse(text)?.known))) return { entries: appBaselineEntries(text, { today }), listedIn: `${APP_BASELINE_FILE} known`, listedFile: APP_BASELINE_FILE };
    return { entries: baselineKnownEntries(text, repoKey), listedIn: `${CENTRAL_BASELINE_FILE} known["${repoKey}"]`, listedFile: CENTRAL_BASELINE_FILE };
  } catch (error) { throw Object.assign(new Error(error.message), { file }); }
}

export function runAppCheck({ repo, mode = "commit", commit, only = null, baseline, printBaseline = false, rules = RULES, tier = null, label = "check", repoKey, central = rightkitCheckout(), now = new Date(), refuse = [], snapshot = null, releaseApps = null } = {}) {
  const lines = [];
  const errLines = [];
  refuse = [...new Set([...refuse, ...RATIFICATION_ONLY])];
  if (tier !== null && !TIERS.includes(tier)) { errLines.push(`${label}: --rule-tier must be compile or release, not ${JSON.stringify(tier)}`); return { findings: [], known: [], stale: [], expired: [], found: [], exitCode: 2, lines, text: "", errLines, errText: errLines.join("\n") }; }
  const finish = (exitCode, extra = {}) => ({ findings: [], known: [], stale: [], expired: [], unapproved: [], found: [], ...extra, exitCode, lines, text: lines.join("\n"), errLines, errText: errLines.join("\n") });
  const unknown = only?.filter((id) => !rules.some((r) => r.id === id)) ?? [];
  if (unknown.length) { errLines.push(`${label}: unknown rule(s): ${unknown.join(", ")} (see --list)`); return finish(2); }
  const tiered = !only && (tier !== null || rules === RULES);
  if (tiered) rules = rulesForTier(tier ?? "compile", rules);
  const tierLabel = tiered ? `${tier ?? "compile"} tier` : "selected";
  if (mode !== "commit" && mode !== "worktree") { errLines.push(`${label}: mode must be commit or worktree, not ${JSON.stringify(mode)}`); return finish(2); }
  if (mode === "worktree" && commit) { errLines.push(`${label}: --worktree and --commit are exclusive`); return finish(2); }
  repo = path.resolve(repo ?? process.cwd());
  const key = repoKey ?? (central && sameDirectory(repo, central) ? "rightkit" : path.basename(repo).toLowerCase());
  const started = Date.now();
  let checked, files, root;
  const inPlace = snapshot !== null && mode === "commit";
  try {
    if (inPlace) {
      root = path.resolve(snapshot);
      checked = resolveCommit(repo, commit ?? "HEAD");
      files = listCommitFiles(repo, checked);
    } else {
      root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-check-"));
      if (mode === "worktree") ({ tree: checked, files } = exportWorktree(repo, root));
      else { checked = resolveCommit(repo, commit ?? "HEAD"); files = exportCommit(repo, checked, root); }
    }
  } catch (error) {
    const unborn = (mode === "worktree" || (commit ?? "HEAD") === "HEAD") && hasNoCommit(repo);
    errLines.push(unborn ? `${label}: the repository has no commit yet; commit first` : `${label}: could not export the commit to check: ${error.message}`);
    if (root && !inPlace) fs.rmSync(root, { recursive: true, force: true });
    return finish(2);
  }
  try {
    const { failures: found, timings } = runRules({ root, commit: checked, files, repo, only, rules, now, tier: tiered ? (tier ?? "compile") : tier, releaseApps });
    // GC-A27: every rule's time is shown, slowest first, so a slow rule is seen on the run that has it (rightkit#2053).
    const slow = [...timings].sort((a, b) => b.ms - a.ms).filter((t) => t.ms >= 1000);
    // --print-baseline's standard output is the JSON alone.
    if (slow.length) (printBaseline ? errLines : lines).push(`${label}: rule times: ${slow.map((t) => `${t.rule} ${(t.ms / 1000).toFixed(1)}s`).join(", ")}`);
    if (printBaseline) {
      lines.push(JSON.stringify([...new Set(found.map((f) => f.identity).filter(Boolean))].sort(), null, 2));
      const unkeyed = found.filter((f) => !f.identity).length;
      if (unkeyed) errLines.push(`${label}: ${unkeyed} finding(s) of rules without an identity are not baselineable and are not listed`);
      return finish(0, { found });
    }
    const today = now.toISOString().slice(0, 10);
    let listed;
    try { listed = loadBaseline({ explicit: baseline, root, central, repoKey: key, today }); }
    catch (error) { errLines.push(`${label}: cannot read the baseline ${error.file}: ${error.message}`); return finish(2); }
    const ranIds = new Set(only ?? rules.map((r) => r.id));
    const ran = (id) => ranIds.has(id.split("|")[0]);
    const pastSunset = (entry) => entry.sunset !== undefined && entry.sunset < today;
    const expired = listed.entries.filter((entry) => pastSunset(entry) && ran(entry.id));
    const applied = applyBaseline(found, listed.entries.filter((entry) => !pastSunset(entry)).map((entry) => entry.id), [...ranIds]);
    const refused = applied.known.filter((f) => refuse.includes(f.rule)).map((f) => ({ ...f, problem: `${f.problem} (the baseline lists it, but the build refuses it)` }));
    const lapsed = new Map(expired.map((entry) => [entry.id, entry]));
    const fresh = [...applied.fresh.map((f) => (f.identity && lapsed.has(f.identity) ? { ...f, problem: `${f.problem} (its baseline entry expired: sunset ${lapsed.get(f.identity).sunset}; ${APP_BASELINE_EXPIRY_RULE})` } : f)), ...refused];
    const known = applied.known.filter((f) => !refuse.includes(f.rule));
    const { stale } = applied;
    let unapproved = [];
    if (!baseline && listed.entries.length) {
      const app = listed.listedFile === APP_BASELINE_FILE;
      const dir = app ? repo : central;
      const anchored = dir ? baselineAtMergeBase(dir, app ? checked : "HEAD", listed.listedFile) : { anchor: null, why: "no RightKit checkout holds the central baseline" };
      if (anchored.anchor === null) lines.push(`NOTE baseline growth was not checked: no merge-base with origin/main (${anchored.why}); ${BASELINE_GROWTH_RULE}`);
      else unapproved = baselineGrowth(listed.entries, anchored.text, { repoKey: key, app }).map((g) => ({ ...g, anchor: anchored.anchor }));
    }
    for (const f of fresh) {
      lines.push(`FAIL ${f.rule}${f.gap ? ` (${f.gap})` : ""}: ${f.problem}`);
      if (f.fix) lines.push(`     fix: ${f.fix}`);
    }
    for (const f of known) lines.push(`KNOWN ${f.rule}: ${f.problem}`);
    for (const id of stale) lines.push(`STALE baseline entry ${id}: no longer found in ${key}; remove it from ${listed.listedIn}`);
    for (const g of unapproved) lines.push(`UNAPPROVED baseline entry ${g.id}: added since the merge-base with origin/main (${g.anchor.slice(0, 12)}) and ${g.problem}; ${BASELINE_GROWTH_RULE}; or fix the finding and drop the entry from ${listed.listedIn}`);
    for (const e of expired) lines.push(`EXPIRED baseline entry ${e.id}: sunset ${e.sunset} has passed (${e.issue}); ${APP_BASELINE_EXPIRY_RULE}${e.added ? ` (${e.added})` : ""}; fix the finding and remove the entry from ${listed.listedIn}`);
    const ruleCount = only ? only.length : rules.length;
    const seconds = ((Date.now() - started) / 1000).toFixed(1);
    const problems = fresh.length + stale.length + expired.length + unapproved.length;
    const result = { findings: fresh, known, stale, expired, unapproved, found };
    if (problems) {
      lines.push(`${label}: ${problems} problem(s) in ${checked.slice(0, 12)} (${ruleCount} rules, ${tierLabel}, ${seconds}s${known.length ? `, ${known.length} known` : ""}). Each would refuse later in CI or publication; fix and commit, then push.`);
      return finish(1, result);
    }
    lines.push(`${label}: ${checked.slice(0, 12)} passed ${ruleCount} rules (${tierLabel}) in ${seconds}s${known.length ? ` (${known.length} known finding(s) in ${listed.listedFile}; fix them, then remove their entries)` : ""}`);
    return finish(0, result);
  } finally {
    if (!inPlace) fs.rmSync(root, { recursive: true, force: true });
  }
}

export const CHECKED_COMMANDS = new Map([
  ["release", "commit"], ["build", "commit"], ["build-app", "commit"], ["package", "commit"], ["qa", "commit"], ["upload", "commit"],
  ["publish", "commit"], ["publish-update", "commit"], ["github", "commit"], ["doctor", "worktree"],
  ["sign-windows", "commit"], ["sign-updater", "commit"], ["create-mac-updater", "commit"],
  ["test", "worktree"], ["web-build", "commit"], ["journeys-build", "commit"], ["windows-identity", "commit"], ["swift-package", "commit"], ["recipe-build", "commit"], ["assemble-app", "commit"], ["stage-sidecar", "worktree"], ["stage-xcframework", "worktree"], ["sign-candidate", "commit"],
  ["addon build", "commit"], ["sign-mac-files", "worktree"], ["direct-release finalize", "commit"],
]);

export function checkedCommandOf(args) {
  const [first, second] = args;
  if (!first) return null;
  if (second && CHECKED_COMMANDS.has(`${first} ${second}`)) return `${first} ${second}`;
  return CHECKED_COMMANDS.has(first) ? first : null;
}

export const BUILD_REFUSES = Object.freeze(["switches-inventory", "version-already-sealed", "sign-receipt-in-snapshot", "tauri-contract"]);
export const RATIFICATION_ONLY = Object.freeze(["mandatory-foundation", "ownership-exceptions"]);

export const RELEASE_TIER_COMMANDS = Object.freeze(new Set(["release", "upload", "publish", "publish-update", "github", "sign-windows", "sign-updater", "create-mac-updater", "sign-candidate", "direct-release finalize"]));
export const tierForCommand = (name, args = []) => (name === "qa" ? (args.includes("installed") ? "release" : "compile") : RELEASE_TIER_COMMANDS.has(name) ? "release" : "compile");

export const UNCHECKED_COMMANDS = new Map([
  ["check", "is the check"],
  ["update", "runs @rightkit/outdated over the app's RightKit pins (right-update); reads no release inputs and builds nothing"],
  ["deps", "the shared dependency lane: reads and updates dependency pins, not the app's release inputs"],
  ["hardening", "scans artifacts named on the command line; reads no source tree"],
  ["harden", "alias of hardening"],
  ["hardeningscan", "alias of hardening"],
  ["engine-locate", "prints the verified path of an installed engine; reads no app source"],
  ["init", "renames the desktop template in place; there is no committed app to check yet"],
  ["pe", "inspects one PE file named on the command line"],
  ["corresponding-source", "archives the local source snapshots a named rows file lists and validates each row itself"],
  ["schema-check", "validates the JSON files named on the command line against a schema"],
  ["icons", "packs PNG frames named on the command line"],
  ["signing-agent", "manages the host signing service; no app"],
  ["mirror-root-artifact", "copies artifacts a build already produced"],
  ["license-notices", "writes third-party notices; no release input"],
  ["toolchain", "installs a pinned toolchain on a runner; no app"],
  ["cargo-target", "prints the cargo target directory from an offline `cargo metadata --no-deps`; compiles nothing"],
  ["ownership", "the ownership scan is its own gate (pre-commit, admission)"],
  ["ownership-approval", "retired no-op"],
  ["ownership-report", "reports ownership across a workspace"],
  ["ownership-mandatory", "reports the mandatory owner set"],
  ["adoption-evidence", "validates a published manifest and an adoption record; a report"],
  ["bundle-scan", "scans bundles named on the command line"],
  ["check-release-dependencies", "reads dependency manifests; a report"],
  ["dist-scan", "scans a built web dist named on the command line"],
  ["identity-scan", "asserts the signature of a path named on the command line"],
  ["apple-profile-create", "provisioning-profile credentials; no app source"],
  ["ios-credentials", "stores or checks App Store Connect credentials; no app source"],
  ["cache", "host build-cache maintenance"],
  ["disk", "host disk maintenance"],
  ["install-app", "installs a signed build made earlier"],
  ["dmg", "takes --app/--out paths, compiles nothing, has no repository"],
  ["apple", "renews a provisioning profile; no app source"],
  ["qualify", "qualifies RightKit crates; preflight and the hosted scans check RightKit"],
  ["inventory", "reports registry drift"],
  ["model", "promotes a runtime model artifact"],
  ["provision-model", "fetches the pinned model bytes a config declares into its resource directory and verifies each against its pin; reads no app source and compiles nothing"],
  ["addon", "every form but `addon build` (which is checked) compiles nothing: doctor validates the config, upload ships only what `addon build` sealed at HEAD, adopt verifies a downloaded add-on against a lock"],
  ["lsclean", "host LaunchServices cleanup"],
  ["generate-dmg-background", "generates an image"],
  ["sync", "plans, synchronizes, or drift-checks standard app build plumbing from right-release.config without compiling"],
  ["direct-release", "its one operation, `direct-release finalize`, is checked; any other form is refused"],
  ["admit-seal", "writes gateAdmission into a sealed release from the gate's stored result; compiles nothing"],
  ["before-compile", "runs the app check itself on HEAD before anything compiles"],
  ["build-helpers", "checks the host's Cargo compiler helpers with a throwaway probe crate; builds no app source"],
  ["install-channels", "publishes install channel files from the facts of a release already built; compiles nothing"],
  ["linux-publish", "publishes Linux artifacts already built, or approves their download; compiles nothing"],
  ["mac-bundle-verify", "inspects a built app bundle or updater archive named on the command line"],
  ["nsis-pack", "packs a payload folder with an NSIS script, both named on the command line"],
  ["nsis-template", "rewrites the Tauri stock NSIS script named on the command line"],
  ["plugin-install", "registers an already built Claude plugin folder on this machine"],
  ["publish-local", "publishes a RightKit package or crate: a crate and @rightkit/release on the gate's record of that commit, any other npm package after Class A runs on that commit"],
  ["kill-processes", "stops running app processes by name before a build; refused by hand"],
  ["runtime-stage", "stages the runtime files the config declares, as a step inside a build; refused by hand"],
  ["rustright-stage", "runs RustRight's own stage scripts on binaries the gate already compiled"],
  ["session-run", "runs a given command in the interactive Windows session; a right-release command in it is checked on its own start"],
  ["ship", "runs doctor, the gate build, package and upload; each right-release step is checked on its own start"],
  ["scan", "runs one preflight rule for the gate; its app-rules id is the app check itself"],
  ["steps", "prints the step list the gate runs"],
  ["typecheck", "runs `tsc --noEmit` as one of the gate's preflight steps"],
]);

export const UNCHECKED_PROOF = new Map([
  ["dmg", [
    ["dmg-build.mjs", '"--app, --out & --volname are required"'],
    ["dmg-build.test.mjs", "installed CLI dispatches dmg build"],
  ]],
  ["addon", [
    ["addon-command.mjs", "manifest.commit !== commit) throw new Error(\"sealed add-on identity mismatch\")"],
    ["addon-command.mjs", '"adopt requires --lock and --output"'],
    ["addon-command.mjs", "run(target.build.cmd, target.build.args, root);"],
  ]],
]);

export function checkModeFor(args) {
  const [first, second] = args;
  if (!first) return null;
  if (first.startsWith("-")) return ["-h", "--help", "-v", "--version"].includes(first) ? null : "commit";
  if (first === "publish" && ["cargo", "npm", "swift"].includes(second)) return null;
  if (first === "qa" && ["audit", "policy", "runner"].includes(second)) return null;
  if (first === "doctor" && args.includes("--all")) return null;
  const key = checkedCommandOf(args);
  return key ? CHECKED_COMMANDS.get(key) : null;
}

export const appDirectory = (args, cwd) => {
  const valueOf = (flag) => {
    const i = args.findIndex((a) => a === flag || a.startsWith(`${flag}=`));
    return i < 0 ? null : args[i] === flag ? args[i + 1] : args[i].slice(flag.length + 1);
  };
  const config = valueOf("--config");
  if (config) return path.dirname(path.resolve(cwd, config));
  const appRoot = valueOf("--app-root");
  return appRoot ? path.resolve(cwd, appRoot) : cwd;
};

const GATE_POST_CLASS_A_LANES = Object.freeze(new Set(["setup", "b", "build", "package", "test"]));

function inGatePostClassA(repo, env = process.env) {
  const gateCommit = String(env.GATE_COMMIT ?? "").trim();
  const gateLane = String(env.GATE_LANE ?? "").trim();
  const gateHome = String(env.GATE_HOME ?? "").trim();
  if (!gateCommit || !gateHome || !GATE_POST_CLASS_A_LANES.has(gateLane)) return false;
  try {
    return gitLookup(["rev-parse", "HEAD"], { cwd: repo }).trim() === gateCommit;
  } catch {
    return false;
  }
}

export function guardCommand({ args, cwd = process.cwd(), run = runAppCheck, source = null, verdict = guardVerdict, env = process.env } = {}) {
  const checkMode = checkModeFor(args);
  if (!checkMode) return null;
  const name = args[0].startsWith("-") ? "build" : checkedCommandOf(args) ?? args[0];
  const mode = source ? "commit" : checkMode;
  const dir = source ? source.repo : appDirectory(args, cwd);
  const repo = source ? source.repo : repoRoot(dir);
  if (!repo) return { exitCode: 1, lines: [`right-release ${name}: the app check needs a git repository and ${dir} is not inside one; nothing was started`] };
  // Inside the Go gate's post-Class-A lanes (setup/b/build/package/test), Class A already passed on this exact commit.
  // Do not re-run lint-policy checks during packaging or setup (GC-A27).
  if (inGatePostClassA(source?.snapshot ?? repo, env)) return null;
  const tier = tierForCommand(name, args);
  const inSnapshot = Boolean(source && typeof source.snapshot === "string" && source.snapshot);
  const kept = inSnapshot ? verdict({ commonDir: source.commonDir, tree: source.tree, tier, refuse: BUILD_REFUSES }) : null;
  if (kept?.passed()) return null;
  // G31 scans the configs of the app this command builds: its repo-relative directory, when it has a config (or --config/--app-root names one). A repo-wide check names none.
  const appRel = (() => {
    if (source) return null;
    const named = args.some((a) => ["--config", "--app-root"].some((flag) => a === flag || a.startsWith(`${flag}=`)));
    if (!named && !["right-release.config.json", "right-release.config.mjs"].some((file) => fs.existsSync(path.join(dir, file)))) return null;
    // The native realpath answers with the on-disk casing. Windows accepts a directory in any casing, and G31 matches this
    // name against the committed paths.
    const rel = path.relative(fs.realpathSync.native(repo), fs.realpathSync.native(dir)).split(path.sep).join("/");
    return rel.startsWith("..") ? null : rel || ".";
  })();
  const result = run({ repo, mode, ...(appRel ? { releaseApps: [appRel] } : {}), ...(source ? { commit: source.commit } : {}), ...(inSnapshot ? { snapshot: source.snapshot } : {}), tier, label: "check", refuse: BUILD_REFUSES });
  if (result.exitCode === 0) { kept?.pass(); return null; }
  const why = result.exitCode === 2 ? "could not run" : "found problems";
  return { exitCode: 1, lines: [...result.lines, ...result.errLines, `right-release ${name}: the app check ${why} in ${repo}; nothing was started. Fix the above and commit, then run it again.`] };
}

export async function main(argv, { out = (s) => process.stdout.write(`${s}\n`), err = (s) => process.stderr.write(`${s}\n`), label = "check", rules = RULES, defaultRepo = null, cwd = process.cwd(), central, now, snapshot = null } = {}) {
  const arg = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
  if (argv.includes("--list")) { for (const r of rules) out(`${r.id}${r.gap ? ` (${r.gap})` : ""} ${tierOf(r)}`); return 0; }
  const tier = arg("--rule-tier") ?? "compile";
  const repo = arg("--repo") ? path.resolve(arg("--repo")) : defaultRepo ?? repoRoot(cwd);
  if (!repo) { err(`${label}: not inside a git repository (use --repo <dir>)`); return 2; }
  const result = runAppCheck({
    repo,
    mode: argv.includes("--worktree") ? "worktree" : "commit",
    commit: arg("--commit"),
    only: arg("--only")?.split(",").filter(Boolean) ?? null,
    baseline: arg("--baseline"),
    printBaseline: argv.includes("--print-baseline"),
    releaseApps: argv.includes("--release-app") ? argv.flatMap((a, i) => (a === "--release-app" && argv[i + 1] ? [argv[i + 1]] : [])) : null,
    rules, tier, label, ...(central === undefined ? {} : { central }), ...(now ? { now } : {}), ...(snapshot ? { snapshot } : {}),
  });
  for (const line of result.lines) out(line);
  for (const line of result.errLines) err(line);
  return result.exitCode;
}

// GC-A15: an app carries no [profile.*] table but [profile.release]. One "<label or dir> ..." line per finding; RightKit's own repository is judged per unit and gives none.
export async function cargoProfileRuleLines({ tracked, snapshotDir, label }) {
  let rightkitRepo = false;
  if (tracked.includes(RIGHTKIT_IDENTITY_FILE)) { try { rightkitRepo = isRightKitIdentity(fs.readFileSync(path.join(snapshotDir, ...RIGHTKIT_IDENTITY_FILE.split("/")), "utf8")); } catch { rightkitRepo = false; } }
  if (rightkitRepo) return [];
  const appRoots = [...new Set(tracked.filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).map((f) => path.posix.dirname(f)))].sort();
  const { scanCargoProfileContract, formatCargoProfileFindings } = await import("./cargo-profile-contract.mjs");
  return appRoots.flatMap((dir) => formatCargoProfileFindings(scanCargoProfileContract(path.join(snapshotDir, ...(dir === "." ? [] : dir.split("/"))), { sources: false }).filter((f) => f.rule === "profile-extra" && /^\[profile\.[^\]]+\] is not allowed/.test(f.message)), dir === "." ? label : dir));
}

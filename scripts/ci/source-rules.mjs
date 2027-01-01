// Rules over RightKit's committed files that no compiler and no test sees: a defect one of them names reaches an app only at run time.
import path from "node:path";
import { crateWideAllows, waiverKindOf, waiversIn } from "./lint-waivers.mjs";
import { git, readJson, readObjects, readText } from "./source-tree.mjs";

const gitLookups = new Map();
function gitLookup(args, { cwd }) {
  const key = JSON.stringify([cwd, args]);
  if (!gitLookups.has(key)) { try { gitLookups.set(key, { out: git(args, { cwd }) }); } catch (error) { gitLookups.set(key, { error }); } }
  const hit = gitLookups.get(key);
  if (hit.error) throw hit.error;
  return hit.out;
}
const FILE_URL_PATHNAME = /new URL\((?:[^()]|\([^()]*\))*import\.meta\.url\s*\)\s*\.pathname/g;
export function fileUrls({ root, files }) {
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
const dirOf = (file) => path.posix.dirname(file);
// The values rightkit-qa's util::platform() returns (crates/rightkit-qa/src/util.rs). Linux joined darwin and windows there; O2 qualifies
// on Linux, so a Linux-only journey is a real requirement, not one that skips forever (rightkit#2225).
export const QA_PLATFORMS = Object.freeze(["darwin", "windows", "linux"]);
export function qaPlatform({ root, files }) {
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
export function testHarness({ root, files }) {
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
export function scenarioSkip({ root, files }) {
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
export function ffmpegReleaseEscape({ root, files }) {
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
const SPEECH_FREE = /^swift\/RightKitSwift\/(?:Sources|Tests)\/.+\.swift$/;
const IMPORT_SPEECH = /^[ \t]*(?:@\w+(?:\([^)]*\))?[ \t]+)*(?:(?:public|internal|package|private|fileprivate|open)[ \t]+)?import[ \t]+(?:(?:struct|class|enum|protocol|typealias|func|var|let)[ \t]+)?Speech\b/m;
export function speechLink({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => SPEECH_FREE.test(f))) {
    const text = readText(root, file);
    if (text === null) continue;
    const hit = IMPORT_SPEECH.exec(blankComments(text));
    if (hit) out.push({ file, subject: file, problem: `${file}:${lineOf(text, hit.index)} imports Speech: RightKitSwift must not link Speech.framework (Apple Speech was removed, rightkit#978)`, fix: "delete the import; Parakeet and Whisper are the only speech engines" });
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
const crateOf = (file) => /^crates\/[^/]+(?=\/)/.exec(file)?.[0] ?? null;
// Moving code is not adding a waiver (crate splits, rightkit#2960). A renamed file is compared with the file it was. A crate that did not exist at the
// anchor may keep, for the whole crate or on one item, the lints that the root of a crate it came from already waived crate-wide for that code.
function movedCode(repo, anchor, commit) {
  const from = new Map(); const parents = new Map();
  let fields = [];
  try { fields = git(["diff", "--name-status", "-z", "-M", "-l0", "--diff-filter=R", anchor, commit ?? "HEAD", "--"], { cwd: repo }).split("\0"); } catch { return { from, allowed: () => new Set() }; }
  for (let i = 0; i + 2 < fields.length; i += 3) {
    const [old, now] = [fields[i + 1], fields[i + 2]];
    from.set(now, old);
    const [source, target] = [crateOf(old), crateOf(now)];
    if (source && target && source !== target) parents.set(target, (parents.get(target) ?? new Set()).add(source));
  }
  const known = new Map();
  const allowed = (file) => {
    const crate = crateOf(file);
    if (!crate || !parents.has(crate)) return new Set();
    if (!known.has(crate)) {
      const roots = [...parents.get(crate)].map((source) => anchor + ":" + source + "/src/lib.rs");
      const objects = readObjects(repo, [anchor + ":" + crate + "/Cargo.toml", ...roots]);
      const isNew = objects.get(anchor + ":" + crate + "/Cargo.toml")?.type !== "blob";
      known.set(crate, new Set(isNew ? roots.flatMap((root) => objects.get(root)?.type === "blob" ? crateWideAllows(objects.get(root).bytes.toString("utf8")) : []) : []));
    }
    return known.get(crate);
  };
  return { from, allowed };
}
// A crate copied from an outside library keeps the waivers it came with that cannot be removed (Adrian, 1 January 2027: "waivers that can't be
// removed can be recorded per crate"). The record is crates/<crate>/upstream-waivers.json: the library and release the code came from, and per file
// and lint set how many waivers stay and why. Only what is recorded is excused: another lint, one more than recorded or a crate without a record is
// still an added waiver, and an entry the code no longer needs is reported, so the record can only shrink with the code.
const UPSTREAM_WAIVERS = "upstream-waivers.json";
const lintKey = (lints) => [...lints].sort().join(",");
function upstreamRecord(root, crate) {
  const record = readJson(root, crate + "/" + UPSTREAM_WAIVERS);
  if (!record) return null;
  const problems = [];
  const text = (v) => typeof v === "string" && v.trim().length > 0;
  if (!text(record.upstream?.name) || !text(record.upstream?.version)) problems.push("names no upstream library and version");
  const kept = new Map();
  for (const entry of Array.isArray(record.waivers) ? record.waivers : []) {
    const ok = text(entry?.file) && !entry.file.includes("..") && Array.isArray(entry.lints) && entry.lints.length > 0 && entry.lints.every(text) && Number.isInteger(entry.count) && entry.count > 0 && text(entry.reason);
    if (!ok) { problems.push("has an entry without file, lints, a count above zero and a reason"); continue; }
    const key = crate + "/" + entry.file + "\n" + lintKey(entry.lints);
    if (kept.has(key)) { problems.push("lists " + entry.file + " [" + lintKey(entry.lints) + "] twice"); continue; }
    kept.set(key, entry.count);
  }
  return { kept, problems };
}
function upstreamKept({ root, files }) {
  const records = new Map(); const out = [];
  for (const file of files) {
    const crate = crateOf(file);
    if (!crate || file !== crate + "/" + UPSTREAM_WAIVERS) continue;
    const record = upstreamRecord(root, crate);
    if (!record) continue;
    records.set(crate, record);
    const where = crate + "/" + UPSTREAM_WAIVERS;
    for (const problem of record.problems) out.push({ file: where, subject: where, problem: where + " " + problem, fix: "give the upstream name and version, and for each entry its file, lints, count and reason" });
    const present = new Map();
    for (const key of record.kept.keys()) {
      const name = key.split("\n")[0];
      if (!present.has(name)) present.set(name, waiversIn(readText(root, name) ?? "", waiverKindOf(name)));
      const have = present.get(name).filter((w) => w.lints?.length && name + "\n" + lintKey(w.lints) === key).length;
      if (have < record.kept.get(key)) out.push({ file: where, subject: where, problem: where + " records " + record.kept.get(key) + " waiver(s) [" + key.split("\n")[1] + "] in " + name.slice(crate.length + 1) + " but the file holds " + have, fix: "lower the count or remove the entry: the record only covers waivers the code still carries" });
    }
  }
  // Takes the recorded waivers out of a file's list, at most the recorded number for each lint set.
  const unrecorded = (file, waivers) => {
    const record = records.get(crateOf(file));
    if (!record) return waivers;
    const left = new Map(record.kept);
    return waivers.filter((w) => {
      if (!w.lints?.length) return true;
      const key = file + "\n" + lintKey(w.lints);
      if (!(left.get(key) > 0)) return true;
      left.set(key, left.get(key) - 1);
      return false;
    });
  };
  return { unrecorded, problems: out };
}
export function lintWaiversAdded({ root, commit, files, repo, sourceBase = null }) {
  const at = sourceBase ? { anchor: sourceBase, how: "the selected source base" } : waiverAnchor(repo, commit);
  if (!at.anchor) return [{ subject: "anchor", problem: "cannot tell which lint waivers this commit adds: " + at.why, fix: "fetch " + at.trunk + " into this repository, then check again" }];
  const upstream = upstreamKept({ root, files });
  const out = [...upstream.problems];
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
  const moved = held.length ? movedCode(repo, at.anchor, commit) : null;
  const was = (file) => at.anchor + ":" + (moved.from.get(file) ?? file);
  const anchored = held.length ? readObjects(repo, held.map(({ file }) => was(file))) : new Map();
  for (const { file, now: all } of held) {
    const allowed = moved.allowed(file);
    const now = upstream.unrecorded(file, all.filter((w) => !(w.lints?.length && w.lints.every((lint) => allowed.has(lint)))));
    const object = anchored.get(was(file));
    let before = 0;
    if (object?.type === "blob") { try { before = waiversIn(object.bytes.toString("utf8"), waiverKindOf(file)).length; } catch { before = 0; } }
    if (now.length > before) out.push({ file, subject: file, problem: file + " holds " + now.length + " lint waiver(s), " + before + " at " + at.anchor.slice(0, 12) + " (" + at.how + "): " + (now.length - before) + " added (" + now.map((w) => "line " + w.line + ": " + w.reason).join("; ") + ")", fix: "remove the added waiver and fix what the lint points at; existing waivers are cleaned up by the repository's own chat and none may be added meanwhile" });
  }
  return out;
}

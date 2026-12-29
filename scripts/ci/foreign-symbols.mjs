#!/usr/bin/env node
// A crate that declares a system function which does not exist compiles, passes and publishes: only the app that calls it fails to link
// (rightkit-document-workspace 0.3.1 declared CFMutableDataCreate). So every function a crate declares for macOS must be in the symbol
// lists of Apple's SDK, or in C source the crate builds itself.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const BLOCK = /^([ \t]*)((?:#\[[^\n]*\]\s*\n[ \t]*)*)(?:unsafe\s+)?extern\s+"(?:C|system|C-unwind)"\s*\{/gm;
// Only a block that is plainly for Apple systems is judged: it links a framework, is configured for macOS, or its file is.
const APPLE_FILE = /(?:^|[/_.-])(?:mac|macos|darwin|apple|ios)(?:[/_.-]|$)/i;
const APPLE = /kind\s*=\s*"framework"|cfg\((?:any\()?\s*(?:target_os\s*=\s*"(?:macos|ios)"|target_vendor\s*=\s*"apple")/;
const notMac = (attributes) => /cfg\((?:windows|not\(target_os\s*=\s*"macos"\)|not\(target_vendor\s*=\s*"apple"\)|target_os\s*=\s*"(?:windows|linux|android)")/.test(attributes);

/** The functions a Rust file declares as foreign and that a macOS build would have to find: [{ name, line }]. */
export function declaredForeign(file, text) {
  const apple = APPLE_FILE.test(file.split("/src/").at(-1)) || APPLE.test(text.slice(0, 600).split("\n").filter((l) => l.startsWith("#![")).join("\n"));
  const out = [];
  for (const m of text.matchAll(BLOCK)) {
    if (notMac(m[2]) || !(apple || APPLE.test(m[2]))) continue;
    const from = m.index + m[0].length;
    const end = /^\s*\}/.test(text.slice(from)) ? from : text.indexOf(`\n${m[1]}}`, from);
    const body = text.slice(from, end < 0 ? text.length : end);
    let renamed = null, skip = false;
    for (const [i, line] of body.split("\n").entries()) {
      const t = line.trim();
      if (t.startsWith("//")) continue;
      if (t.startsWith("#[")) { renamed = /link_name\s*=\s*"([^"]+)"/.exec(t)?.[1] ?? renamed; skip ||= notMac(t); }
      const name = /\bfn\s+(\w+)/.exec(t)?.[1];
      if (!name || t.endsWith("{")) continue;
      if (!skip) out.push({ name: renamed ?? name, line: text.slice(0, from).split("\n").length + i });
      renamed = null; skip = false;
    }
  }
  return out;
}

/** Every symbol the SDKs' .tbd lists name. */
export function sdkSymbols(sdks) {
  const known = new Set();
  const walk = (dir, depth) => {
    let entries;
    try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const e of entries) {
      const at = path.join(dir, e.name);
      if (e.isDirectory() && depth > 0) walk(at, depth - 1);
      else if (e.name.endsWith(".tbd") && !e.isSymbolicLink()) for (const s of readFileSync(at, "utf8").matchAll(/[\s'"[,](?:_)(\w[\w$]*)/g)) known.add(s[1].replace(/\$.*$/, ""));
    }
  };
  for (const sdk of sdks) { walk(path.join(sdk, "usr/lib"), 2); walk(path.join(sdk, "System/Library/Frameworks"), 6); }
  return known;
}

/** Declared functions found neither in the SDK nor in the crate's own C sources. `files` maps a crate's directory to its tracked files. */
export function missingSymbols({ root, crates, known, read = (f) => readFileSync(f, "utf8") }) {
  const problems = [];
  for (const [dir, files] of crates) {
    const wanted = files.filter((f) => f.endsWith(".rs")).flatMap((f) => declaredForeign(f, read(path.join(root, f))).map((d) => ({ ...d, file: f }))).filter((d) => !known.has(d.name) && !d.name.startsWith("host_")); // host_…: supplied by the app that embeds the crate
    if (!wanted.length) continue;
    const own = files.filter((f) => /\.(?:rs|c|cc|cpp|m|mm|h|hpp|swift|s|S)$/.test(f)).map((f) => read(path.join(root, f))).join("\n");
    for (const d of wanted) {
      const built = new RegExp(`(?:extern\\s+"C(?:-unwind)?"\\s+fn\\s+|@_cdecl\\("|export_name\\s*=\\s*")${d.name}\\b`).test(own)
        || files.some((f) => /\.(?:c|cc|cpp|m|mm|s|S)$/.test(f) && new RegExp(`\\b${d.name}\\s*\\(`).test(read(path.join(root, f))));
      if (!built) problems.push(`${d.file}:${d.line}: ${d.name} is in no macOS or iOS SDK library and the crate ${dir} does not build it: an app that calls it will not link`);
    }
  }
  return problems;
}

export function checkForeignSymbols({ root, only = null, files = null, platform = process.platform, exec = execFileSync, symbols = sdkSymbols } = {}) {
  if (platform !== "darwin") return { notRun: "Apple's SDK is only on a Mac" };
  const sdks = ["macosx", "iphoneos"].flatMap((sdk) => { try { return [exec("xcrun", ["--sdk", sdk, "--show-sdk-path"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim()]; } catch { return []; } }).filter((dir) => existsSync(dir));
  if (!sdks.length) return { notRun: "no Apple SDK is installed" };
  const crates = new Map();
  const listed = files?.filter((f) => f.startsWith("crates/")) ?? exec("git", ["ls-files", "-z", "crates"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 }).split("\0").filter(Boolean);
  for (const f of listed) {
    const dir = f.split("/").slice(0, 2).join("/");
    if (only && !only.includes(path.basename(dir)) || dir.endsWith("-sys")) continue; // a -sys crate's declarations are generated from its library's header
    if (existsSync(path.join(root, f))) crates.set(dir, [...(crates.get(dir) ?? []), f]);
  }
  // Reading the SDK's lists is the slow part, so only a crate that declares something pays for it.
  const declares = [...crates.values()].flat().some((f) => f.endsWith(".rs") && declaredForeign(f, readFileSync(path.join(root, f), "utf8")).length);
  return { problems: declares ? missingSymbols({ root, crates, known: symbols(sdks) }) : [] };
}

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
  const found = checkForeignSymbols({ root, only: process.argv.length > 2 ? process.argv.slice(2) : null });
  if (found.notRun) console.log(`foreign-symbols: not run: ${found.notRun}`);
  for (const problem of found.problems ?? []) console.error(`FAIL foreign-symbols ${problem}`);
  if (found.problems?.length) process.exitCode = 1;
  else if (!found.notRun) console.log("foreign-symbols: every declared system function exists");
}

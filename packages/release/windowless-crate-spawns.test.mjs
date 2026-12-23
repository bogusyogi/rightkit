import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";

// GUI apps & background services built on RightKit must never flash a console window on Windows.
// A console-subsystem child of a windowless parent gets a fresh visible console unless its spawner
// passes CREATE_NO_WINDOW, so every crate-source `std::process::Command::new` must, within the
// lines that build it, either hide the window or be compiled only off Windows. `OwnedCommand`
// (rightkit-child-process) hides by default. An explicit `// windowless: <reason>` comment just above a
// spawn documents a site that hides it elsewhere (e.g. hands the Command to OwnedCommand).
const crates = path.resolve(import.meta.dirname, "../../crates");
// clap::Command builds a command-line definition; it starts no process.
const SPAWN = /(?<![A-Za-z_])(?<!clap::)Command::new\(/;
// A quoted "Command::new(" is data a crate searches for, not a spawn.
const STRING_LITERAL = /"(?:\\.|[^"\\])*"/g;
const HIDDEN = /creation_flags|CREATE_NO_WINDOW|\bhidden\(|hide_console\(|NoWindow|no_window\(|hide_background_process|spawn_hidden_logged|OwnedCommand::from_command|windows_hide/;
const LAUNCH = /\.(?:spawn|output|status)\(|from_command\(|spawn_hidden_logged\(|hide_background_process\(|\bfinish\(/;
// OwnedCommand's own constructor: `from_command` starts every command hidden on Windows (windows_hidden: true).
const OWNED_COMMAND_CONSTRUCTOR = { file: "rightkit-child-process/src/owned.rs", line: /^\s*(?:let\s+\w+\s*=\s*)?Self::from_command\(Command::new\(program\)\);?\s*$/ };
// Session::spawn_with_child hands its command to a launcher; the crate's own launcher (Session::spawn) is OwnedCommand::from_command.
const LAUNCHER_HANDOFF = { file: "rightkit-agents/src/session.rs", line: /^\s*let mut command = Command::new\(&program\);\s*$/, via: "OwnedCommand::from_command(command).spawn()" };
// rightkit-apple-ops drives Xcode, simctl and the Apple profilers: it has no Windows build to hide a console in.
const MACOS_ONLY_FILE = /(^|[\\/])(macos([\\/]|\.rs$)|mac\.rs$|apple_helper\.rs$|rightkit-apple-ops[\\/])/;

function rustFiles(directory) {
  const out = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) out.push(...rustFiles(file));
    else if (entry.name.endsWith(".rs")) out.push(file);
  }
  return out;
}

// ---- cfg evaluation: is code under this attribute compiled into a normal (non-test) Windows build? ----
// Three-valued: true / false / null (unknown). Unknown (features, debug_assertions, custom cfgs) counts as
// reachable, so only code that is certainly absent from a Windows build is skipped.
function tokenize(expression) {
  return expression.match(/"(?:[^"\\]|\\.)*"|[A-Za-z_][A-Za-z0-9_]*|[(),=]/g) ?? [];
}
export function cfgOnWindows(expression) {
  const tokens = tokenize(expression);
  let at = 0;
  const parse = () => {
    const name = tokens[at++];
    if (tokens[at] === "(") {
      at += 1;
      const args = [];
      while (tokens[at] !== ")" && at < tokens.length) { args.push(parse()); if (tokens[at] === ",") at += 1; }
      at += 1;
      if (name === "not") return args[0] === null ? null : !args[0];
      if (name === "all") return args.includes(false) ? false : args.includes(null) ? null : true;
      if (name === "any") return args.includes(true) ? true : args.includes(null) ? null : false;
      return null;
    }
    if (tokens[at] === "=") {
      at += 1;
      const value = (tokens[at++] ?? "").replaceAll('"', "");
      if (name === "target_os") return value === "windows";
      if (name === "target_family") return value === "windows";
      if (name === "target_vendor") return value === "pc" ? null : false;
      return null;
    }
    if (name === "windows") return true;
    if (name === "unix" || name === "test") return false;
    return null;
  };
  return parse();
}

const code = (line) => line.replace(/"(?:[^"\\]|\\.)*"/g, '""').replace(/'(?:[^'\\]|\\.)'/g, "' '").replace(/\/\/.*$/, "");

/** `#[cfg(<expr>)]` (or `#![cfg(<expr>)]`) on this line: { expression, rest } with rest the text after the attribute. */
function cfgAttribute(line) {
  const start = line.search(/#!?\[cfg\(/);
  if (start < 0) return null;
  const open = line.indexOf("(", start);
  let depth = 0;
  for (let i = open; i < line.length; i += 1) {
    if (line[i] === "(") depth += 1;
    else if (line[i] === ")" && --depth === 0) {
      const after = line.slice(i + 1).replace(/^\s*\]/, "");
      return { inner: line.slice(start).startsWith("#!"), expression: line.slice(open + 1, i), rest: after.trim() };
    }
  }
  return null;
}

/** Which lines of a Rust file are certainly not compiled into a normal Windows build. */
export function linesAbsentOnWindows(lines) {
  const absent = new Array(lines.length).fill(false);
  for (let index = 0; index < lines.length; index += 1) {
    const attr = cfgAttribute(lines[index]);
    if (!attr || attr.inner || cfgOnWindows(attr.expression) !== false) continue;
    // The gated item starts after the attribute (same line) or on the next non-attribute, non-blank line.
    let start = index;
    let text = attr.rest;
    while (!text || /^#\[/.test(text.trim())) {
      start += 1;
      if (start >= lines.length) break;
      text = lines[start].trim();
      if (text.startsWith("//")) text = "";
    }
    if (start >= lines.length) continue;
    let depth = 0;
    let opened = false;
    let end = start;
    for (; end < lines.length; end += 1) {
      const body = end === start && start === index ? attr.rest : code(lines[end]);
      for (const ch of code(body)) {
        if (ch === "{") { depth += 1; opened = true; } else if (ch === "}") depth -= 1;
      }
      if (opened ? depth <= 0 : code(body).includes(";")) break;
    }
    for (let l = index; l <= Math.min(end, lines.length - 1); l += 1) absent[l] = true;
    index = Math.min(end, lines.length - 1);
  }
  return absent;
}

/** Files and directories that are wholly gated away from Windows: `#![cfg(..)]` inside, or `#[cfg(..)] mod x;` outside. */
function gatedPaths(files) {
  const gated = new Set();
  for (const file of files) {
    const lines = readFileSync(file, "utf8").split(/\r?\n/);
    lines.forEach((line, index) => {
      const attr = cfgAttribute(line);
      if (!attr || cfgOnWindows(attr.expression) !== false) return;
      if (attr.inner) { gated.add(file); return; }
      let text = attr.rest;
      let at = index;
      let pathAttribute = null;
      while (!text || /^#\[/.test(text.trim())) { pathAttribute = /^#\[path\s*=\s*"([^"]+)"\]/.exec(text.trim())?.[1] ?? pathAttribute; at += 1; if (at >= lines.length) return; text = lines[at].trim(); }
      const declared = text.match(/^(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;/);
      if (!declared) return;
      const dir = path.dirname(file);
      // `#[path = "x.rs"] mod m;` names its file; `mod m;` finds m.rs or m/mod.rs.
      if (pathAttribute) { gated.add(path.join(dir, pathAttribute)); return; }
      gated.add(path.join(dir, `${declared[1]}.rs`));
      gated.add(path.join(dir, declared[1], "mod.rs"));
      gated.add(path.join(dir, declared[1]));
    });
  }
  return gated;
}
const inGated = (file, gated) => {
  for (let current = file; current !== path.dirname(current); current = path.dirname(current)) if (gated.has(current)) return true;
  return false;
};

/** Functions of this file that hide the window of the `&mut Command` passed to them, directly or through another such function. */
function hidingHelpers(lines) {
  const functions = [];
  lines.forEach((line, index) => {
    const declared = /^\s*(?:pub(?:\([^)]*\))?\s+)?fn\s+(\w+)\s*\(\s*(\w+)\s*:\s*&mut\s+(?:std::process::)?Command\b/.exec(line);
    if (!declared) return;
    let depth = 0, opened = false, end = index;
    for (; end < lines.length; end += 1) {
      for (const ch of code(lines[end])) { if (ch === "{") { depth += 1; opened = true; } else if (ch === "}") depth -= 1; }
      if (opened && depth <= 0) break;
    }
    functions.push({ name: declared[1], parameter: declared[2], body: lines.slice(index + 1, end + 1).map(code).join("\n") });
  });
  const hiding = new Set();
  for (let grew = true; grew;) {
    grew = false;
    for (const { name, parameter, body } of functions) {
      if (hiding.has(name)) continue;
      const direct = new RegExp(`\\b${parameter}\\b[^;]*?\\.(?:creation_flags|windows_hide)\\(`).test(body);
      if (direct || [...hiding].some((helper) => new RegExp(`\\b${helper}\\(\\s*${parameter}\\b`).test(body))) { hiding.add(name); grew = true; }
    }
  }
  return [...hiding];
}

/** True when the function holding `index` has already returned on Windows: `if !cfg!(<false on Windows>) { return ..; }` at its top level. */
function returnedOnWindows(lines, index) {
  let start = index;
  while (start >= 0 && !/^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s/.test(lines[start])) start -= 1;
  if (start < 0) return false;
  const indent = `${/^\s*/.exec(lines[start])[0]}    `;
  for (let at = start + 1; at + 2 < index; at += 1) {
    const guard = /^(\s*)if !cfg!\((.*)\) \{$/.exec(lines[at]);
    if (guard && guard[1] === indent && cfgOnWindows(guard[2]) === false && /^\s*return\b.*;$/.test(lines[at + 1]) && lines[at + 2] === `${indent}}`) return true;
  }
  return false;
}

export function unhiddenSpawns(root = crates) {
  const violations = [];
  for (const crate of readdirSync(root, { withFileTypes: true })) {
    if (!crate.isDirectory()) continue;
    const src = path.join(root, crate.name, "src");
    let files;
    try { files = rustFiles(src); } catch { continue; }
    const gated = gatedPaths(files);
    for (const file of files) {
      const relative = path.relative(root, file).replaceAll("\\", "/");
      // `tests.rs` is a crate's #[cfg(test)] module: no built app contains it.
      if (MACOS_ONLY_FILE.test(relative) || path.basename(file) === "tests.rs" || inGated(file, gated)) continue;
      const lines = readFileSync(file, "utf8").split(/\r?\n/);
      const absent = linesAbsentOnWindows(lines);
      const helpers = hidingHelpers(lines);
      lines.forEach((line, index) => {
        if (!SPAWN.test(line.replace(STRING_LITERAL, '""')) || line.trimStart().startsWith("//") || absent[index]) return;
        // Only the lines that build this command, up to where it launches or is handed off.
        let end = index;
        while (end < Math.min(lines.length - 1, index + 30) && !LAUNCH.test(lines[end])) end += 1;
        const window = lines.slice(index, end + 1).join("\n");
        if (HIDDEN.test(window) || returnedOnWindows(lines, index)) return;
        const variable = /\blet\s+(?:mut\s+)?(\w+)\s*=\s*(?:std::process::)?Command::new\(/.exec(line)?.[1];
        // A helper of this file hides it, or it is meant to share the caller's terminal (and so its console).
        if (variable && [...helpers, "status_inherited_terminal"].some((helper) => new RegExp(`\\b${helper}\\(\\s*&mut\\s+${variable}\\b`).test(window))) return;
        if (relative === LAUNCHER_HANDOFF.file && LAUNCHER_HANDOFF.line.test(line) && lines.some((l) => l.includes(LAUNCHER_HANDOFF.via))) return;
        if (relative === OWNED_COMMAND_CONSTRUCTOR.file && OWNED_COMMAND_CONSTRUCTOR.line.test(line)) return;
        if (lines.slice(Math.max(0, index - 3), index + 1).some((l) => l.includes("// windowless:"))) return;
        violations.push(`${relative}:${index + 1}: ${line.trim()}`);
      });
    }
  }
  return violations;
}

test("crate-source child processes never open a console window on Windows", () => {
  assert.deepEqual(unhiddenSpawns(), [], "add CREATE_NO_WINDOW (creation_flags(0x0800_0000)), spawn through OwnedCommand, or document with `// windowless: <reason>`");
});

test("the guard flags an unhidden spawn & accepts hidden, off-Windows & documented ones", async () => {
  const { mkdtempSync, mkdirSync, writeFileSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const root = mkdtempSync(path.join(tmpdir(), "rk-windowless-"));
  try {
    mkdirSync(path.join(root, "demo", "src"), { recursive: true });
    writeFileSync(path.join(root, "demo", "src", "lib.rs"), [
      "fn bad() { let _ = std::process::Command::new(\"git\").output(); }",
      "fn good() {",
      "    let mut c = std::process::Command::new(\"git\");",
      "    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }",
      "    let _ = c.output();",
      "}",
      "#[cfg(target_os = \"macos\")]",
      "fn mac() { let _ = std::process::Command::new(\"open\").status(); }",
      "fn documented() {",
      "    // windowless: handed to OwnedCommand later",
      "    let _c = std::process::Command::new(\"x\");",
      "}",
      "fn owned() { let _ = OwnedCommand::new(\"ffmpeg\"); }",
      "fn cli() { let _ = clap::Command::new(\"x\"); }",
      "const NEEDLE: &str = \"Command::new(\";",
    ].join("\n"));
    assert.deepEqual(unhiddenSpawns(root), ["demo/src/lib.rs:1: fn bad() { let _ = std::process::Command::new(\"git\").output(); }"]);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test("cfg expressions: only code certainly absent from a normal Windows build is skipped", () => {
  const cases = { 'unix': false, 'test': false, 'target_os = "macos"': false, 'target_os = "linux"': false, 'not(windows)': false, 'not(target_os = "windows")': false,
    'all(unix, not(target_os = "macos"))': false, 'any(target_os = "macos", target_os = "linux")': false, 'all(test, windows)': false,
    'windows': true, 'target_os = "windows"': true, 'not(test)': true, 'not(unix)': true, 'any(unix, windows)': true, 'any(unix, target_os = "windows")': true,
    'feature = "x"': null, 'debug_assertions': null, 'all(unix, feature = "x")': false, 'any(unix, feature = "x")': null, 'not(feature = "x")': null };
  for (const [expression, expected] of Object.entries(cases)) assert.equal(cfgOnWindows(expression), expected, expression);
});

async function scan(files) {
  const { mkdtempSync, mkdirSync, writeFileSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const root = mkdtempSync(path.join(tmpdir(), "rk-windowless-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(path.dirname(path.join(root, "demo", "src", name)), { recursive: true });
      writeFileSync(path.join(root, "demo", "src", name), text);
    }
    return unhiddenSpawns(root);
  } finally { rmSync(root, { recursive: true, force: true }); }
}
const BARE = 'let _ = std::process::Command::new("git").output();';

test("spawns inside #[cfg(test)] modules are skipped however deep, and the scan resumes after the module closes", async () => {
  const filler = Array.from({ length: 80 }, (_, i) => `    fn filler_${i}() {}`);
  const found = await scan({ "lib.rs": [
    "pub fn run() {}",
    "#[cfg(test)]", "mod tests {", "    use super::*;", ...filler, `    fn t() { ${BARE} }`, "}",
    `fn after_tests() { ${BARE} }`,
  ].join("\n") });
  // line 1 pub fn, 2-3 attribute + mod, 4 use, 5-84 filler, 85 test fn, 86 closing brace, 87 the spawn.
  assert.deepEqual(found, [`demo/src/lib.rs:87: fn after_tests() { ${BARE} }`]);
});

test("spawns in cfg(unix) / cfg(not(windows)) items, blocks and statements are skipped; the next ungated item is not", async () => {
  const found = await scan({ "lib.rs": [
    "#[cfg(unix)]", "fn unix_only() {", `    ${BARE}`, "}",
    "#[cfg(not(windows))]", "mod posix {", "    pub fn go() {", `        ${BARE}`, "    }", "}",
    "#[cfg(all(unix, not(target_os = \"macos\")))]", `fn linux_only() { ${BARE} }`,
    "fn mixed() {", "    #[cfg(unix)]", "    {", `        ${BARE}`, "    }", "}",
    `fn windows_reachable() { ${BARE} }`,
  ].join("\n") });
  assert.deepEqual(found, [`demo/src/lib.rs:19: fn windows_reachable() { ${BARE} }`]);
});

test("a real Windows-reachable bare spawn is still caught: cfg(windows), cfg(any(unix, windows)), cfg(not(test)), cfg(feature), and no cfg", async () => {
  const found = await scan({ "lib.rs": [
    "#[cfg(windows)]", `fn a() { ${BARE} }`,
    "#[cfg(any(unix, windows))]", `fn b() { ${BARE} }`,
    "#[cfg(not(test))]", `fn c() { ${BARE} }`,
    "#[cfg(feature = \"extra\")]", `fn d() { ${BARE} }`,
    `fn e() { ${BARE} }`,
  ].join("\n") });
  assert.deepEqual(found.map((f) => f.split(":")[1]), ["2", "4", "6", "8", "9"]);
});

test("a cfg(unix) item does not exempt later code within 40 lines (the old nearest-attribute rule did)", async () => {
  const found = await scan({ "lib.rs": ["#[cfg(unix)]", "fn unix_helper() {}", "fn windows_path() {", `    ${BARE}`, "}"].join("\n") });
  assert.deepEqual(found, [`demo/src/lib.rs:4: ${BARE}`]);
});

test("files gated away from Windows are skipped: #![cfg(unix)] inside, #[cfg(unix)] mod x; outside, and their children", async () => {
  const found = await scan({
    "lib.rs": ["#[cfg(unix)]", "mod process_unix;", "#[cfg(not(windows))]", "pub mod posix;", "mod portable;", ""].join("\n"),
    "process_unix.rs": `pub fn go() { ${BARE} }\n`,
    "posix/mod.rs": `pub fn go() { ${BARE} }\n`,
    "posix/nested.rs": `pub fn go() { ${BARE} }\n`,
    "inner.rs": `#![cfg(unix)]\npub fn go() { ${BARE} }\n`,
    "portable.rs": `pub fn go() { ${BARE} }\n`,
  });
  assert.deepEqual(found, [`demo/src/portable.rs:1: pub fn go() { ${BARE} }`]);
});

test("the OwnedCommand constructor exemption is exact: the same line elsewhere is still flagged", async () => {
  const found = await scan({ "owned.rs": "impl X { pub fn new(program: P) -> Self {\n    Self::from_command(Command::new(program))\n} }\n" });
  assert.equal(found.length, 1);
});

test("a helper that hides the spawned command, an inherited terminal & an early return off macOS are followed; another command is not", async () => {
  const found = await scan({ "lib.rs": [
    "fn harden(command: &mut std::process::Command) {",
    "    command.creation_flags(0x0800_0000);",
    "}",
    "fn twice(cmd: &mut Command) {", "    harden(cmd);", "}",
    "fn a() {", "    let mut git = Command::new(\"git\");", "    twice(&mut git);", "    let _ = git.output();", "}",
    "fn b() {", "    let mut shell = Command::new(\"sh\");", "    status_inherited_terminal(&mut shell);", "}",
    "fn c() {", "    if !cfg!(target_os = \"macos\") {", "        return;", "    }", `    ${BARE}`, "}",
    "fn d(other: &mut Command) {", "    let mut git = Command::new(\"git\");", "    harden(other);", "    let _ = git.output();", "}",
  ].join("\n") });
  assert.deepEqual(found, ['demo/src/lib.rs:23: let mut git = Command::new("git");']);
});

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { formatWhy, hostOf, manifestPaths, namesPlatformCode, npmSystemsFor, systemsFor, systemsReason } from "./check-systems.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const LX = ["linux"];
const LM = ["linux", "macos"];
const LW = ["linux", "windows"];
const ALL = ["linux", "macos", "windows"];
const manifest = { "Cargo.toml": '[package]\nname = "demo"\nversion = "0.1.0"\n' };

/** A throwaway repository: `crates` maps a crate name to its files (path under crates/<name>/ -> text), `config` is ci/gate.config.json. */
function withRepo(crates, config, check) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "check-systems-"));
  try {
    fs.mkdirSync(path.join(root, "ci"));
    fs.writeFileSync(path.join(root, "ci", "gate.config.json"), JSON.stringify(config));
    for (const [name, files] of Object.entries(crates)) {
      for (const [file, text] of Object.entries(files)) {
        fs.mkdirSync(path.dirname(path.join(root, "crates", name, file)), { recursive: true });
        fs.writeFileSync(path.join(root, "crates", name, file), text);
      }
    }
    return check(root);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

/** The systems of each named crate, given as its files (a Cargo.toml defaults to a plain one). */
function systemsOfEach(cases, config = { rust: {} }) {
  const crates = Object.fromEntries(Object.entries(cases).map(([name, files]) => [name, { ...manifest, ...files }]));
  return withRepo(crates, config, (root) => Object.fromEntries(Object.keys(cases).map((name) => [name, systemsFor(name, root)])));
}

test("a system is linux, macos or windows, and each reads the gate's host row of the same name", () => {
  assert.equal(hostOf("linux"), "linux");
  assert.equal(hostOf("macos"), "darwin");
  assert.equal(hostOf("windows"), "win32");
  assert.throws(() => hostOf("freebsd"), /unknown system "freebsd"/);
  assert.throws(() => hostOf("toString"), /unknown system "toString"/);
});

test("linux is always checked: a crate with no platform code, or only a platform name in a non-Rust file, is linux only", () => {
  assert.deepEqual(systemsOfEach({
    plain: { "src/lib.rs": "pub fn value() -> u32 { 1 }\n" },
    notes: { "src/lib.rs": "fn a() {}\n", "src/notes.txt": "#[cfg(windows)]\n" },
  }), { plain: LX, notes: LX });
});

test("macOS is needed for target_os ios or macos, target_vendor apple, std::os::macos or darwin, and a cfg! of macOS", () => {
  assert.deepEqual(systemsOfEach({
    "os-macos": { "src/lib.rs": '#[cfg(target_os = "macos")]\nfn a() {}\n' },
    "os-ios": { "src/lib.rs": '#[cfg(target_os = "ios")]\nfn a() {}\n' },
    vendor: { "src/lib.rs": '#[cfg(target_vendor = "apple")]\nfn a() {}\n' },
    "std-macos": { "src/lib.rs": "use std::os::macos::fs::MetadataExt;\n" },
    "std-darwin": { "src/lib.rs": "use std::os::darwin::raw;\n" },
    "cfg-macro": { "src/lib.rs": 'pub fn a() -> bool { if cfg!(target_os = "macos") { true } else { false } }\n' },
    nested: { "src/lib.rs": '#[cfg(all(unix, target_os = "macos"))]\nfn a() {}\n' },
  }), {
    "os-macos": LM, "os-ios": LM, vendor: LM, "std-macos": LM, "std-darwin": LM, "cfg-macro": LM, nested: LM,
  });
});

test("macOS is needed for a macOS target table, Objective-C or Swift source, a framework link, and a comparison of the OS name with macos", () => {
  assert.deepEqual(systemsOfEach({
    table: { "Cargo.toml": `${manifest["Cargo.toml"]}\n[target.'cfg(target_os = "macos")'.dependencies]\nobjc = "0.2"\n` },
    objc: { "src/native/bridge.m": "int a;\n" },
    objcxx: { "src/native/bridge.mm": "int a;\n" },
    swift: { "src/native/Bridge.swift": "let a = 1\n" },
    "build-framework": { "build.rs": 'fn main() { println!("cargo:rustc-link-lib=framework=Foundation"); }\n' },
    "link-framework": { "src/lib.rs": '#[link(name = "CoreFoundation", kind = "framework")]\nextern "C" {}\n' },
    "consts-macos": { "src/lib.rs": 'pub fn m() -> bool { std::env::consts::OS == "macos" }\n' },
    "build-macos": { "build.rs": 'fn main() { if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos" {} }\n' },
  }), {
    table: LM, objc: LM, objcxx: LM, swift: LM, "build-framework": LM, "link-framework": LM, "consts-macos": LM, "build-macos": LM,
  });
});

test("the safety net: code for macOS behind not(any(windows, target_os = \"linux\")) gets a Mac, with its file and line", () => {
  withRepo({ net: { ...manifest, "src/lib.rs": '#[cfg(not(any(windows, target_os = "linux")))]\npub fn mac() {}\n' } }, { rust: {} }, (root) => {
    assert.deepEqual(systemsFor("net", root), LM);
    assert.match(systemsReason("net", root).macos[0], /^crates\/net\/src\/lib\.rs:1: #\[cfg\(not\(any\(windows, target_os = "linux"\)\)\)\]$/);
  });
});

test("not(target_os = \"linux\") asks for both macOS and Windows: it holds on each and not on Linux", () => {
  assert.deepEqual(systemsOfEach({ neg: { "src/lib.rs": '#[cfg(not(target_os = "linux"))]\nfn a() {}\n' } }), { neg: ALL });
});

test("Windows is needed for cfg(windows), target_os, target_family, target_env msvc, and std::os::windows", () => {
  assert.deepEqual(systemsOfEach({
    "cfg-windows": { "src/lib.rs": "#[cfg(windows)]\nfn a() {}\n" },
    "os-windows": { "src/lib.rs": '#[cfg(target_os = "windows")]\nfn a() {}\n' },
    family: { "src/lib.rs": '#[cfg(target_family = "windows")]\nfn a() {}\n' },
    msvc: { "src/lib.rs": '#[cfg(target_env = "msvc")]\nfn a() {}\n' },
    "std-windows": { "src/lib.rs": "use std::os::windows::fs::MetadataExt;\n" },
  }), {
    "cfg-windows": LW, "os-windows": LW, family: LW, msvc: LW, "std-windows": LW,
  });
});

test("windows-sys, windows and winapi in a target table ask for Windows, whatever the table's cfg; a Windows triple does too", () => {
  assert.deepEqual(systemsOfEach({
    "table-cfg": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[target.'cfg(windows)'.dependencies]\nwinapi = "0.3"\n` },
    "table-unix-sys": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[target.'cfg(unix)'.dependencies]\nwindows-sys = "0.59"\n` },
    "table-triple": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[target.x86_64-pc-windows-msvc.dependencies]\nserde = "1"\n` },
    "table-unix-other": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[target.'cfg(unix)'.dependencies]\nlibc = "0.2"\n` },
  }), {
    "table-cfg": LW, "table-unix-sys": LW, "table-triple": LW, "table-unix-other": LX,
  });
});

test("not(unix) and not(any(unix, ...)) ask for Windows only: they hold on Windows and not on Linux", () => {
  assert.deepEqual(systemsOfEach({
    "not-unix": { "src/lib.rs": "#[cfg(not(unix))]\nfn a() {}\n" },
    "not-any-unix": { "src/lib.rs": '#[cfg(not(any(unix, target_os = "wasi")))]\nfn a() {}\n' },
  }), { "not-unix": LW, "not-any-unix": LW });
});

test("cfg(unix) and target_family unix ask for a Mac too, since Linux and macOS run Unix code differently; cfg(not(windows)) alone asks for nothing extra", () => {
  assert.deepEqual(systemsOfEach({
    unix: { "src/lib.rs": "#[cfg(unix)]\nfn a() {}\n" },
    family: { "src/lib.rs": '#[cfg(target_family = "unix")]\nfn a() {}\n' },
    "unix-not-windows-os": { "src/lib.rs": '#[cfg(all(unix, not(target_os = "windows")))]\nfn a() {}\n' },
    "std-unix": { "src/lib.rs": "use std::os::unix::fs::PermissionsExt;\n" },
    "not-windows": { "src/lib.rs": "#[cfg(not(windows))]\nfn a() {}\n" },
  }), { unix: LM, family: LM, "unix-not-windows-os": LM, "std-unix": LM, "not-windows": LX });
  withRepo({ unix: { ...manifest, "src/lib.rs": "#[cfg(unix)]\nfn a() {}\n" } }, { rust: {} }, (root) => {
    assert.match(systemsReason("unix", root).macos[0], /^Unix code, which Linux and macOS run differently: crates\/unix\/src\/lib\.rs:1: /);
  });
});

test("a path into std::os::unix, libc, nix or rustix asks for a Mac; the same text in a comment or a string does not", () => {
  assert.deepEqual(systemsOfEach({
    "libc-path": { "src/lib.rs": "pub fn pid() -> i32 { unsafe { libc::getpid() } }\n" },
    "nix-path": { "src/lib.rs": "use nix::sys::signal;\n" },
    "rustix-path": { "src/lib.rs": "pub fn fd() { let _ = rustix::fs::flock; }\n" },
    "libc-comment": { "src/lib.rs": "// libc::getpid() and std::os::unix\n/* nix::sys */\npub fn a() {}\n" },
    "libc-string": { "src/lib.rs": 'pub fn a() -> &\'static str { "libc::getpid std::os::unix" }\n' },
  }), { "libc-path": LM, "nix-path": LM, "rustix-path": LM, "libc-comment": LX, "libc-string": LX });
});

test("a feature named for Apple or macOS in [features] asks for a Mac; another feature name does not", () => {
  assert.deepEqual(systemsOfEach({
    "apple-feature": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[features]\nfast-apple-datapath = []\n` },
    "macos-feature": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[features]\n"macos-ui" = ["dep:x"]\n` },
    "plain-feature": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[features]\nunix-sockets = []\n` },
  }), { "apple-feature": LM, "macos-feature": LM, "plain-feature": LX });
});

test("over the repository's publishable crates, the rule agrees with a plain search: macOS where the code says macos or cfg(unix), windows where it says windows", () => {
  const cratesRoot = path.join(ROOT, "crates");
  const rustText = (directory) => {
    let text = "";
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      if (entry.name === "target") continue;
      const file = path.join(directory, entry.name);
      if (entry.isDirectory()) text += rustText(file);
      else if (entry.name.endsWith(".rs")) text += `\n${fs.readFileSync(file, "utf8")}`;
    }
    return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
  };
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, "ci", "gate.config.json"), "utf8"));
  const listed = new Set(Object.keys(config.rust ?? {}).filter((name) => config.rust[name].platforms !== undefined));
  const macSearch = /target_os\s*=\s*"macos"|cfg\(\s*unix\s*\)/;
  const windowsSearch = /cfg\(\s*windows\s*\)|target_os\s*=\s*"windows"/;
  const missing = [];
  let checked = 0;
  for (const name of fs.readdirSync(cratesRoot).sort()) {
    const manifestFile = path.join(cratesRoot, name, "Cargo.toml");
    if (!fs.existsSync(manifestFile) || /^\s*publish\s*=\s*false/m.test(fs.readFileSync(manifestFile, "utf8"))) continue;
    if (listed.has(name)) continue;
    checked += 1;
    const text = rustText(path.join(cratesRoot, name));
    const systems = systemsFor(name, ROOT);
    if (macSearch.test(text) && !systems.includes("macos")) missing.push(`${name}: macos not checked`);
    if (windowsSearch.test(text) && !systems.includes("windows")) missing.push(`${name}: windows not checked`);
  }
  assert.ok(checked > 0, "some publishable crates were read");
  assert.deepEqual(missing, [], "crates the plain search finds but the rule does not check");
});

test("an expression the reader cannot evaluate asks for all three, and the reason says so: cfg_if!, the OS name or the target variable with no comparison", () => {
  withRepo({
    macro: { ...manifest, "src/lib.rs": "cfg_if::cfg_if! {\n    if #[cfg(unix)] { fn a() {} }\n}\n" },
    consts: { ...manifest, "src/lib.rs": "pub fn os() -> &'static str { std::env::consts::OS }\n" },
    matched: { ...manifest, "src/lib.rs": "pub fn os() { match std::env::consts::OS { _ => {} } }\n" },
    "cargo-var": { ...manifest, "build.rs": 'fn main() { println!("{}", std::env::var("CARGO_CFG_TARGET_OS").unwrap()); }\n' },
  }, { rust: {} }, (root) => {
    for (const crate of ["macro", "consts", "matched", "cargo-var"]) assert.deepEqual(systemsFor(crate, root), ALL, crate);
    assert.match(systemsReason("macro", root).windows[0], /^unclear, so all three: crates\/macro\/src\/lib\.rs:1: cfg_if::cfg_if! \{$/);
    assert.match(systemsReason("consts", root).macos[0], /^unclear, so all three: crates\/consts\/src\/lib\.rs:1: /);
  });
});

test("namesPlatformCode: a platform cfg, a std::os platform path, or the OS name read at run time names platform code; a feature value, a test cfg, a comment or target_arch does not", () => {
  for (const text of ["#[cfg(windows)]\nfn a() {}", 'if cfg!(target_os = "macos") {}', "#[cfg(unix)]\nfn a() {}", "use std::os::unix::fs::PermissionsExt;", "const OS: &str = std::env::consts::OS;", 'let t = std::env::var("CARGO_CFG_TARGET_OS");']) assert.equal(namesPlatformCode(text), true, text);
  for (const text of ['#[cfg(feature = "windows")]', "#[cfg(test)]\nfn windows() {}", "// #[cfg(windows)]", "use std::os::raw::c_char;", '#[cfg(target_arch = "x86_64")]']) assert.equal(namesPlatformCode(text), false, text);
});

test("a platform name in a comment, in a feature value or in a test-only cfg is not platform code: such a crate is linux only", () => {
  assert.deepEqual(systemsOfEach({
    commented: { "src/lib.rs": '// #[cfg(windows)]\n/* #[cfg(target_os = "macos")] */\nfn a() {}\n' },
    "feature-value": { "src/lib.rs": '#[cfg(feature = "windows")]\nfn a() {}\n' },
    "escaped-value": { "src/lib.rs": '#[cfg(feature = "x\\\\")]\nfn windows() {}\n' },
    "test-only": { "src/lib.rs": "#[cfg(test)]\nfn windows() {}\n" },
    "not-test": { "src/lib.rs": "#[cfg(all(not(test), any(feature = \"x\")))]\nfn windows() {}\n" },
  }), {
    commented: LX, "feature-value": LX, "escaped-value": LX, "test-only": LX, "not-test": LX,
  });
});

test("a cfg is read across lines, and only its first predicate counts for cfg_attr; a target_arch alone is no platform", () => {
  assert.deepEqual(systemsOfEach({
    "multi-attr": { "src/lib.rs": '#[cfg_attr(\n    target_family = "windows",\n    ignore = "x"\n)]\nfn a() {}\n' },
    "multi-all": { "src/lib.rs": '#[cfg(\n  all(\n    test,\n    target_os = "macos"\n  )\n)]\nfn a() {}\n' },
    "quoted-or": { "src/lib.rs": '#[cfg(any(feature = "a)", windows))]\nfn a() {}\n' },
    arch: { "src/lib.rs": '#[cfg(target_arch = "x86_64")]\nfn a() {}\n' },
  }), { "multi-attr": LW, "multi-all": LM, "quoted-or": LW, arch: LX });
});

test("the platforms list of ci/gate.config.json is exact: it names the systems whatever the code says", () => {
  withRepo({
    listed: { ...manifest, "src/lib.rs": "#[cfg(windows)]\nfn a() {}\n" },
    coded: { ...manifest, "src/lib.rs": "#[cfg(windows)]\nfn a() {}\n" },
    demo: { ...manifest, "src/lib.rs": "fn a() {}\n" },
  }, { rust: { listed: { platforms: ["darwin"] }, demo: { platforms: ["win32", "linux"] } } }, (root) => {
    assert.deepEqual(systemsFor("listed", root), ["macos"], "an explicit list is exactly the systems it names");
    assert.deepEqual(systemsFor("demo", root), LW);
    assert.deepEqual(systemsFor("coded", root), LW, "a crate with no list keeps the rule");
    assert.deepEqual(systemsReason("listed", root).macos, ["ci/gate.config.json rust.listed.platforms"]);
  });
});

test("an unknown host in the platforms list is refused by name", () => {
  withRepo({ bad: { ...manifest } }, { rust: { bad: { platforms: ["solaris"] } } }, (root) => {
    assert.throws(() => systemsFor("bad", root), /rust\.bad\.platforms names unknown host "solaris"/);
  });
});

test("systemsReason names the file and line that asks for each system, and formatWhy prints them; a system nothing asks for is not needed", () => {
  withRepo({ x: { ...manifest, "src/lib.rs": "pub fn a() {}\n#[cfg(windows)]\nfn w() {}\n" } }, { rust: {} }, (root) => {
    const reasons = systemsReason("x", root);
    assert.deepEqual(reasons.macos, []);
    assert.equal(reasons.windows.length, 1);
    assert.match(reasons.windows[0], /^crates\/x\/src\/lib\.rs:2: #\[cfg\(windows\)\]$/);
    const text = formatWhy("x", root);
    assert.match(text, /^x$/m);
    assert.match(text, /^  macos: not needed$/m);
    assert.match(text, /^  windows: crates\/x\/src\/lib\.rs:2: #\[cfg\(windows\)\]$/m);
  });
});

test("platform code in tests, examples, benches and in a path the manifest names outside src counts", () => {
  assert.deepEqual(systemsOfEach({
    "in-tests": { "tests/t.rs": "#[cfg(windows)]\nfn a() {}\n" },
    "in-examples": { "examples/e/main.rs": "fn main() { let _ = std::os::windows::fs::symlink_file; }\n" },
    "in-benches": { "benches/b.rs": '#[cfg(target_os = "macos")]\nfn a() {}\n' },
    "named-lib": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[lib]\npath = "../lib-shared/root.rs"\n` },
    "lib-shared": { "root.rs": "#[cfg(unix)]\nfn a() {}\n" },
  }), {
    "in-tests": LW, "in-examples": LW, "in-benches": LM, "named-lib": LM, "lib-shared": LM,
  });
});

test("code under target/ and a dependency's path does not count: only what the crate builds is read", () => {
  assert.deepEqual(systemsOfEach({
    "built-output": { "src/lib.rs": "fn a() {}\n", "target/debug/x.rs": "#[cfg(windows)]\nfn a() {}\n" },
    "dependency-path": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[dependencies]\nlocal = { path = "../local" }\n`, "src/lib.rs": "fn a() {}\n", "../local/src/lib.rs": "#[cfg(windows)]\nfn a() {}\n" },
  }), { "built-output": LX, "dependency-path": LX });
});

test("platform code in a [[bin]] or [[test]] path named outside the crate's folder counts", () => {
  assert.deepEqual(systemsOfEach({
    "named-bin": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[[bin]]\nname = "tool"\npath = "../tool-shared/tool.rs"\n` },
    "tool-shared": { "tool.rs": "#[cfg(windows)]\nfn main() {}\n" },
    "named-test": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[[test]]\nname = "t"\npath = "../checks-shared/t.rs"\n` },
    "checks-shared": { "t.rs": '#[cfg(target_os = "macos")]\nfn a() {}\n' },
  }), { "named-bin": LW, "named-test": LM, "tool-shared": LW, "checks-shared": LM });
});

test("a target path written as a TOML literal string, in single quotes, is read as the path it names", () => {
  assert.deepEqual(systemsOfEach({
    literal: { "Cargo.toml": `${manifest["Cargo.toml"]}\n[lib]\npath = '../literal-shared/root.rs'\n` },
    "literal-shared": { "root.rs": "#[cfg(windows)]\nfn a() {}\n" },
  }), { literal: LW, "literal-shared": LW });
});

test("a crate with no src folder is checked from its manifest and build script alone", () => {
  assert.deepEqual(systemsOfEach({
    bare: {},
    scripted: { "build.rs": "fn main() {}\n" },
    "named-deep": { "src/win/sys/raw.rs": "#[cfg(windows)]\nfn a() {}\n", "src/lib.rs": "mod win;\n" },
  }), { bare: LX, scripted: LX, "named-deep": LW });
});

test("a build script named outside the crate's folder counts: its OS name with no comparison asks for all three", () => {
  assert.deepEqual(systemsOfEach({
    "named-build": { "Cargo.toml": '[package]\nname = "named-build"\nversion = "0.1.0"\nbuild = "../build-shared/gen.rs"\n' },
    "build-shared": { "gen.rs": "fn main() { let _ = std::env::consts::OS; }\n" },
  }), { "named-build": ALL, "build-shared": ALL });
});

test("a crate name that is not a folder name, or a crate with no manifest, is refused by name", () => {
  withRepo({ demo: { ...manifest } }, { rust: {} }, (root) => {
    assert.throws(() => systemsFor("../demo", root), /not a crate name: "\.\.\/demo"/);
    assert.throws(() => systemsFor("missing", root), /unknown crate "missing": no crates\/missing\/Cargo\.toml/);
    assert.deepEqual(systemsFor("demo", root), LX);
  });
});

test("a crate that is not in the repository is named, not skipped", () => {
  withRepo({}, { rust: {} }, (root) => {
    assert.throws(() => systemsFor("rightkit-no-such-crate", root), /rightkit-no-such-crate/);
  });
});

test("manifestPaths reads the target and build paths, and only those: not a dependency's path", () => {
  assert.deepEqual(
    manifestPaths('[lib]\npath = "a.rs"\n[[bin]]\nname = "x"\npath = "src/bin/x.rs"\n[dependencies]\nq = { path = "../q" }\n[package]\nbuild = "b.rs"\n'),
    ["a.rs", "src/bin/x.rs", "b.rs"],
  );
});

test("a [target] header in a comment, or an ordinary table, is not a target table", () => {
  assert.deepEqual(systemsOfEach({
    "comment-only": { "Cargo.toml": `${manifest["Cargo.toml"]}\n# [target.'cfg(windows)'.dependencies]\n[dependencies]\nserde = "1"\n` },
  }), { "comment-only": LX });
});

test("the command line prints each crate's systems as JSON; --why prints the reasons; no crate is a usage error", () => {
  const script = fileURLToPath(new URL("./check-systems.mjs", import.meta.url));
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  const real = fs.readdirSync(path.join(ROOT, "crates"))[0];
  const printed = run(real);
  assert.equal(printed.status, 0, printed.stderr);
  const json = JSON.parse(printed.stdout);
  assert.deepEqual(Object.keys(json), [real]);
  assert.equal(json[real][0], "linux");
  const why = run("--why", real);
  assert.equal(why.status, 0, why.stderr);
  assert.match(why.stdout, new RegExp(`^${real}$`, "m"));
  assert.match(why.stdout, /^  linux: every crate$/m);
  // A system with one reason prints it on its own line; with several, the header line is followed by the reasons below it.
  assert.match(why.stdout, /^  macos(?::$|: )/m);
  assert.match(why.stdout, /^  windows(?::$|: )/m);
  const none = run();
  assert.equal(none.status, 1);
  assert.equal(none.stdout, "");
  assert.match(none.stderr, /usage: check-systems\.mjs/);
  const unknown = run("rightkit-no-such-crate");
  assert.equal(unknown.status, 1);
  assert.match(unknown.stderr, /unknown crate "rightkit-no-such-crate"/);
});

/** A throwaway repository root with packages: name -> { file: text }. */
function withPackages(packages, check) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "npm-systems-"));
  try {
    for (const [name, files] of Object.entries(packages)) {
      for (const [file, text] of Object.entries(files)) {
        fs.mkdirSync(path.dirname(path.join(root, "packages", name, file)), { recursive: true });
        fs.writeFileSync(path.join(root, "packages", name, file), text);
      }
    }
    return check(root);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
const NPM_MANIFEST = { "package.json": '{"name":"p","version":"1.0.0"}\n' };
const THREE = ["linux", "macos", "windows"];

test("a npm package with a platform check in its sources has own code: macos and windows as well as linux", () => {
  withPackages({
    byProcess: { ...NPM_MANIFEST, "src/index.ts": "export const s = process.platform;\n" },
    byOs: { ...NPM_MANIFEST, "src/index.mjs": 'import os from "node:os";\nexport const t = os.platform();\n' },
    byName: { ...NPM_MANIFEST, "src/index.js": 'if (x === "darwin") run();\n' },
  }, (root) => {
    for (const pkg of ["byProcess", "byOs", "byName"]) assert.deepEqual(npmSystemsFor(pkg, root), THREE, pkg);
  });
});

test("an os or cpu field in package.json, and a .cmd, .ps1 or .sh file in the package, make it own code", () => {
  withPackages({
    byField: { "package.json": '{"name":"o","version":"1.0.0","os":["win32"]}\n' },
    byCpu: { "package.json": '{"name":"c","version":"1.0.0","cpu":["x64"]}\n' },
    byScript: { ...NPM_MANIFEST, "scripts/run.ps1": "Write-Host hi\n" },
    byBatch: { ...NPM_MANIFEST, "bin/run.cmd": "@echo hi\n" },
  }, (root) => {
    for (const pkg of ["byField", "byCpu", "byScript", "byBatch"]) assert.deepEqual(npmSystemsFor(pkg, root), THREE, pkg);
  });
});

test("a platform name in a comment, in a test file, or in a URL is not own code: such a package is linux only", () => {
  withPackages({
    inComment: { ...NPM_MANIFEST, "src/index.ts": '// process.platform === "win32"\n/* os.platform() */\nexport const a = 1;\n' },
    inTest: { ...NPM_MANIFEST, "src/index.test.ts": 'if (x === "win32") check();\n', "tests/unit.mjs": 'const y = "darwin";\n' },
    inUrl: { ...NPM_MANIFEST, "src/index.ts": 'export const u = "https://win32.example/darwin";\n' },
    plain: { ...NPM_MANIFEST, "src/index.ts": "export const a = 1;\n" },
  }, (root) => {
    for (const pkg of ["inComment", "inTest", "inUrl", "plain"]) assert.deepEqual(npmSystemsFor(pkg, root), ["linux"], pkg);
  });
});

test("a package folder that is not a folder name, or has no package.json, is refused by name", () => {
  withPackages({ real: { ...NPM_MANIFEST } }, (root) => {
    assert.throws(() => npmSystemsFor("../real", root), /not a package folder name/);
    assert.throws(() => npmSystemsFor("missing", root), /unknown package "missing"/);
  });
});

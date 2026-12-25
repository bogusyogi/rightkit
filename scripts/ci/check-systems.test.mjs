import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { hostOf, manifestNamesTarget, manifestPaths, namesPlatformCode, npmSystemsFor, systemsFor } from "./check-systems.mjs";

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

test("a system is linux, macos or windows, and each reads the gate's host row of the same name", () => {
  assert.equal(hostOf("linux"), "linux");
  assert.equal(hostOf("macos"), "darwin");
  assert.equal(hostOf("windows"), "win32");
  assert.throws(() => hostOf("freebsd"), /unknown system "freebsd"/);
});

test("every crate is checked on linux; macos and windows only when it has own code for a system", () => {
  assert.deepEqual(systemsFor("rightkit-env"), ["linux"]);
  assert.deepEqual(systemsFor("rightkit-agents"), ["linux", "macos", "windows"]);
  assert.deepEqual(systemsFor("rightkit-browser"), ["linux", "macos", "windows"]);
});

test("a crate written for some systems only is checked on those and no other", () => {
  assert.deepEqual(systemsFor("rightkit-mesh-ffi"), ["macos"]);
  assert.deepEqual(systemsFor("rightkit-tts-qwen"), ["macos", "windows"]);
  assert.deepEqual(systemsFor("rightkit-tts-qwen-sys"), ["macos", "windows"]);
});

test("a crate that is not in the repository is named, not skipped", () => {
  assert.throws(() => systemsFor("rightkit-no-such-crate"), /rightkit-no-such-crate/);
});

test("platform code is found in cfg, cfg!, cfg_attr over several lines, std::os, env::consts and CARGO_CFG_TARGET", () => {
  for (const text of [
    "#[cfg(windows)]\nfn a() {}",
    'if cfg!(target_os = "macos") {}',
    '#[cfg_attr(\n    target_family = "unix",\n    ignore = "x"\n)]',
    "#[cfg(\n  all(\n    test,\n    target_arch = \"x86_64\"\n  )\n)]",
    "use std::os::unix::fs::PermissionsExt;",
    "const OS: &str = std::env::consts::OS;",
    'let target = std::env::var("CARGO_CFG_TARGET_OS");',
  ]) assert.equal(namesPlatformCode(text), true, text);
  for (const text of [
    "#[cfg(test)]\nmod tests {}",
    '#[cfg(feature = "windows")]',
    "#[cfg(not(debug_assertions))]",
    "use std::os::raw::c_char;",
  ]) assert.equal(namesPlatformCode(text), false, text);
});

test("a [target...] table in Cargo.toml is own code; a comment or an ordinary table is not", () => {
  assert.equal(manifestNamesTarget("[target.'cfg(windows)'.dependencies]\nwinapi = \"0.3\"\n"), true);
  assert.equal(manifestNamesTarget('[target."cfg(unix)"]\n'), true);
  assert.equal(manifestNamesTarget("[target.x86_64-pc-windows-msvc.dependencies]\n"), true);
  assert.equal(manifestNamesTarget('# [target.x]\n[dependencies]\nserde = "1"\n'), false);
  assert.equal(manifestNamesTarget('[package]\nname = "x"\n'), false);
});

test("a cfg is read to its own closing parenthesis: a platform name after it is not in the cfg", () => {
  assert.equal(namesPlatformCode("#[cfg(test)]\nfn windows() {}"), false);
  assert.equal(namesPlatformCode('#[cfg(feature = "x")]\nfn windows() {}'), false);
  assert.equal(namesPlatformCode('#[cfg(all(not(test), any(feature = "x")))]\nfn windows() {}'), false);
  assert.equal(namesPlatformCode("#[cfg(not(windows))]"), true);
  assert.equal(namesPlatformCode("#[cfg(all(unix, not(test)))]"), true);
});

test("a quote, bracket or escape inside a cfg's string does not end the cfg or change what it names", () => {
  assert.equal(namesPlatformCode('#[cfg(feature = "x\\\\")]\nfn windows() {}'), false);
  assert.equal(namesPlatformCode('#[cfg(feature = "say \\"unix\\"")]'), false);
  assert.equal(namesPlatformCode('#[cfg(feature = "a)", windows)]'), true);
  assert.equal(namesPlatformCode('#[cfg(feature = "(", unix)]'), true);
});

test("each kind of platform code makes a crate own code: a cfg key, a std::os path, a build script variable", () => {
  withRepo({
    "by-cfg": { ...manifest, "src/lib.rs": "#[cfg(unix)]\nfn a() {}\n" },
    "by-path": { ...manifest, "src/lib.rs": "use std::os::windows::fs::MetadataExt;\n" },
    "by-build": { ...manifest, "build.rs": 'fn main() { println!("{}", std::env::var("CARGO_CFG_TARGET_OS").unwrap()); }\n' },
  }, { rust: {} }, (root) => {
    for (const crate of ["by-cfg", "by-path", "by-build"]) assert.deepEqual(systemsFor(crate, root), ["linux", "macos", "windows"], crate);
  });
});

test("code that names no platform stays on linux: a test-only cfg, a feature value, a non-Rust file", () => {
  withRepo({
    "test-cfg": { ...manifest, "src/lib.rs": "#[cfg(test)]\nfn windows() {}\n" },
    "feature-value": { ...manifest, "src/lib.rs": '#[cfg(feature = "windows")]\nfn a() {}\n' },
    "notes": { ...manifest, "src/lib.rs": "fn a() {}\n", "src/notes.txt": "#[cfg(windows)]\n" },
  }, { rust: {} }, (root) => {
    for (const crate of ["test-cfg", "feature-value", "notes"]) assert.deepEqual(systemsFor(crate, root), ["linux"], crate);
  });
});

test("platform code in a folder below src counts", () => {
  withRepo({
    deep: { ...manifest, "src/lib.rs": "mod win;\n", "src/win/sys/raw.rs": "#[cfg(windows)]\nfn a() {}\n" },
  }, { rust: {} }, (root) => assert.deepEqual(systemsFor("deep", root), ["linux", "macos", "windows"]));
});

test("a crate with no src folder is checked from its manifest and build script alone", () => {
  withRepo({
    bare: { ...manifest },
    scripted: { ...manifest, "build.rs": "fn main() {}\n" },
    targeted: { "Cargo.toml": `${manifest["Cargo.toml"]}\n[target.'cfg(windows)'.dependencies]\nwinapi = "0.3"\n` },
  }, { rust: {} }, (root) => {
    assert.deepEqual(systemsFor("bare", root), ["linux"]);
    assert.deepEqual(systemsFor("scripted", root), ["linux"]);
    assert.deepEqual(systemsFor("targeted", root), ["linux", "macos", "windows"]);
  });
});

test("a crate name that is not a folder name, or a crate with no manifest, is refused by name", () => {
  withRepo({ demo: { ...manifest } }, { rust: {} }, (root) => {
    assert.throws(() => systemsFor("../demo", root), /not a crate name: "\.\.\/demo"/);
    assert.throws(() => systemsFor("missing", root), /unknown crate "missing": no crates\/missing\/Cargo\.toml/);
    assert.deepEqual(systemsFor("demo", root), ["linux"]);
  });
});

test("an explicit platforms list is exactly the systems it names, and an unknown host is refused by name", () => {
  const config = { rust: { demo: { platforms: ["win32", "linux"] }, mac: { platforms: ["darwin"] }, bad: { platforms: ["solaris"] } } };
  withRepo({ demo: { ...manifest }, mac: { ...manifest }, bad: { ...manifest } }, config, (root) => {
    assert.deepEqual(systemsFor("demo", root), ["linux", "windows"]);
    assert.deepEqual(systemsFor("mac", root), ["macos"]);
    assert.throws(() => systemsFor("bad", root), /rust\.bad\.platforms names unknown host "solaris"/);
  });
});

test("hostOf refuses names that only look like systems, such as an inherited property", () => {
  assert.throws(() => hostOf("toString"), /unknown system "toString"/);
});

test("the command line prints each crate's systems as JSON, and with no crate refuses with the usage and exit code 1", () => {
  const script = fileURLToPath(new URL("./check-systems.mjs", import.meta.url));
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  const printed = run("rightkit-env", "rightkit-agents");
  assert.equal(printed.status, 0, printed.stderr);
  assert.deepEqual(JSON.parse(printed.stdout), { "rightkit-env": ["linux"], "rightkit-agents": ["linux", "macos", "windows"] });
  const none = run();
  assert.equal(none.status, 1);
  assert.equal(none.stdout, "");
  assert.match(none.stderr, /usage: check-systems\.mjs <crate>\.\.\./);
  const unknown = run("rightkit-no-such-crate");
  assert.equal(unknown.status, 1);
  assert.match(unknown.stderr, /unknown crate "rightkit-no-such-crate"/);
});

test("platform code in tests, examples and benches counts, and so does code in a path the manifest names outside src", () => {
  withRepo({
    "in-tests": { ...manifest, "tests/t.rs": "#[cfg(windows)]\nfn a() {}\n" },
    "in-examples": { ...manifest, "examples/e/main.rs": "fn main() { let _ = std::os::unix::fs::symlink; }\n" },
    "in-benches": { ...manifest, "benches/b.rs": '#[cfg(target_os = "macos")]\nfn a() {}\n' },
    "named-lib": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[lib]\npath = "../lib-shared/root.rs"\n` },
    "lib-shared": { "root.rs": "#[cfg(unix)]\nfn a() {}\n" },
  }, { rust: {} }, (root) => {
    for (const crate of ["in-tests", "in-examples", "in-benches", "named-lib"]) assert.deepEqual(systemsFor(crate, root), ["linux", "macos", "windows"], crate);
  });
});

test("code under target/ and a dependency's path do not count: only what the crate builds is read", () => {
  withRepo({
    "built-output": { ...manifest, "src/lib.rs": "fn a() {}\n", "target/debug/x.rs": "#[cfg(windows)]\nfn a() {}\n" },
    "dependency-path": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[dependencies]\nlocal = { path = "../local" }\n`, "src/lib.rs": "fn a() {}\n", "../local/src/lib.rs": "#[cfg(windows)]\nfn a() {}\n" },
  }, { rust: {} }, (root) => {
    assert.deepEqual(systemsFor("built-output", root), ["linux"]);
    assert.deepEqual(systemsFor("dependency-path", root), ["linux"]);
  });
});

test("platform code in a [[bin]] or [[test]] path named outside the crate's folder counts", () => {
  withRepo({
    "named-bin": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[[bin]]\nname = "tool"\npath = "../tool-shared/tool.rs"\n` },
    "tool-shared": { "tool.rs": "#[cfg(windows)]\nfn main() {}\n" },
    "named-test": { "Cargo.toml": `${manifest["Cargo.toml"]}\n[[test]]\nname = "t"\npath = "../checks-shared/t.rs"\n` },
    "checks-shared": { "t.rs": '#[cfg(target_os = "macos")]\nfn a() {}\n' },
  }, { rust: {} }, (root) => {
    assert.deepEqual(systemsFor("named-bin", root), ["linux", "macos", "windows"]);
    assert.deepEqual(systemsFor("named-test", root), ["linux", "macos", "windows"]);
  });
});

test("a target path written as a TOML literal string, in single quotes, is read as the path it names", () => {
  withRepo({
    literal: { "Cargo.toml": `${manifest["Cargo.toml"]}\n[lib]\npath = '../literal-shared/root.rs'\n` },
    "literal-shared": { "root.rs": "#[cfg(windows)]\nfn a() {}\n" },
  }, { rust: {} }, (root) => assert.deepEqual(systemsFor("literal", root), ["linux", "macos", "windows"]));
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

test("a build script named outside the crate's folder counts", () => {
  withRepo({
    "named-build": { "Cargo.toml": '[package]\nname = "named-build"\nversion = "0.1.0"\nbuild = "../build-shared/gen.rs"\n' },
    "build-shared": { "gen.rs": "fn main() { let _ = std::env::consts::OS; }\n" },
  }, { rust: {} }, (root) => assert.deepEqual(systemsFor("named-build", root), ["linux", "macos", "windows"]));
});

test("manifestPaths reads the target and build paths, and only those: not a dependency's path", () => {
  assert.deepEqual(
    manifestPaths('[lib]\npath = "a.rs"\n[[bin]]\nname = "x"\npath = "src/bin/x.rs"\n[dependencies]\nq = { path = "../q" }\n[package]\nbuild = "b.rs"\n'),
    ["a.rs", "src/bin/x.rs", "b.rs"],
  );
});

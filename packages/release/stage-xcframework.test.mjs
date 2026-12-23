import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { checkXcframeworkSources, loadXcframeworkConfig, parseStageXcframeworkArgs, stageXcframework } from "./stage-xcframework.mjs";

const argv = ["--crate", "core", "--targets", "aarch64-apple-ios", "--headers", "include", "--out", "Vendor/core.xcframework", "--features", "kws", "--require-symbol", "init", "--source", "core,include"];

function fixture() {
  const cwd = mkdtempSync(path.join(os.tmpdir(), "rightkit-xcframework-"));
  for (const [file, body] of [["core/Cargo.toml", "[package]\n"], ["include/core.h", "int init(void);\n"], ["libcore.a", "lib"]]) {
    mkdirSync(path.dirname(path.join(cwd, file)), { recursive: true });
    writeFileSync(path.join(cwd, file), body);
  }
  return cwd;
}

function stage(cwd, symbols) {
  const built = [];
  const message = { reason: "compiler-artifact", manifest_path: path.join(cwd, "core", "Cargo.toml"), target: { name: "core", kind: ["staticlib"] }, filenames: [path.join(cwd, "libcore.a")] };
  const result = stageXcframework(parseStageXcframeworkArgs(argv), {
    cwd,
    platform: "darwin",
    log: () => {},
    run: (command, args) => { built.push(args); return { status: 0, stdout: `${JSON.stringify(message)}\n` }; },
    nm: () => ({ stdout: symbols }),
    xcodebuild: (command, args) => {
      const out = args.at(-1);
      mkdirSync(out, { recursive: true });
      writeFileSync(path.join(out, "Info.plist"), "plist");
      return { status: 0 };
    },
  });
  return { ...result, built };
}

test("passes features, records the source digest and checks it", () => {
  const cwd = fixture();
  const { receipt, built } = stage(cwd, "0000 T _init\n");
  assert.ok(built[0].join(" ").includes("--features kws"));
  assert.match(receipt.sourceSha256, /^[0-9a-f]{64}$/);
  const check = parseStageXcframeworkArgs(["--check", "--out", "Vendor/core.xcframework", "--source", "core,include"]);
  assert.equal(checkXcframeworkSources(check, { cwd, log: () => {} }).sourceSha256, receipt.sourceSha256);
  writeFileSync(path.join(cwd, "include", "core.h"), "changed\n");
  assert.throws(() => checkXcframeworkSources(check, { cwd, log: () => {} }), /stale/);
});

test("refuses a library without a required symbol", () => {
  const cwd = fixture();
  assert.throws(() => stage(cwd, "0000 T _other\n"), /does not export init/);
  assert.equal(existsSync(path.join(cwd, "Vendor")), false);
});

test("--check needs a source", () => {
  assert.throws(() => parseStageXcframeworkArgs(["--check", "--out", "a.xcframework"]), /--source/);
});

const config = {
  root: ".",
  crate: "core",
  features: ["kws"],
  targets: ["aarch64-apple-ios"],
  out: "Vendor/core.xcframework",
  headers: ["include/core.h"],
  dependencyHeaders: [{ package: "dep", file: "include/dep.h" }],
  sources: ["core", "include/core.h"],
  optionalSources: ["gone"],
  receipt: { file: "SOURCE_HASH.json", product: "core.xcframework" },
  env: { DEPLOYMENT: "17.0" },
};

function configured() {
  const cwd = fixture();
  for (const [file, body] of [["core/src/a.rs", "a"], ["core/src/a/b.rs", "b"], ["dep/include/dep.h", "h"], ["xc.json", JSON.stringify(config)]]) {
    mkdirSync(path.dirname(path.join(cwd, file)), { recursive: true });
    writeFileSync(path.join(cwd, file), body);
  }
  return cwd;
}

function segmentedDigest(cwd, names) {
  const hash = createHash("sha256");
  for (const name of names) {
    for (const part of [Buffer.from(name), readFileSync(path.join(cwd, name))]) {
      const size = Buffer.alloc(8);
      size.writeBigUInt64BE(BigInt(part.length));
      hash.update(size).update(part);
    }
  }
  return hash.digest("hex");
}

test("a config check accepts a receipt inside the framework, ordered path segment by segment", () => {
  const cwd = configured();
  const opts = loadXcframeworkConfig(path.join(cwd, "xc.json"), { check: true });
  const receipt = path.join(cwd, "Vendor", "core.xcframework", "SOURCE_HASH.json");
  assert.throws(() => checkXcframeworkSources(opts, { log: () => {} }), /missing source receipt/);
  mkdirSync(path.dirname(receipt), { recursive: true });
  const sourceHash = segmentedDigest(cwd, ["core/Cargo.toml", "core/src/a/b.rs", "core/src/a.rs", "include/core.h"]);
  writeFileSync(receipt, JSON.stringify({ schema: 1, sourceHash }));
  assert.equal(checkXcframeworkSources(opts, { log: () => {} }).sourceSha256, sourceHash);
  writeFileSync(path.join(cwd, "core", "src", "a.rs"), "changed");
  assert.throws(() => checkXcframeworkSources(opts, { log: () => {} }), /stale/);
});

test("a config build assembles the headers and writes the receipt inside the framework", () => {
  const cwd = configured();
  const staticlib = path.join(cwd, "target", "triple", "release", "libcore.a");
  mkdirSync(path.dirname(staticlib), { recursive: true });
  writeFileSync(staticlib, "lib");
  const headers = [];
  const seen = [];
  const { receipt, out } = stageXcframework(loadXcframeworkConfig(path.join(cwd, "xc.json")), {
    platform: "darwin",
    env: {},
    log: () => {},
    git: (command, args) => ({ status: 0, stdout: `${args.includes("--show-toplevel") ? cwd : "abc"}\n` }),
    run: (command, args, options) => {
      seen.push(options.env.DEPLOYMENT);
      if (args[1] === "metadata") return { status: 0, stdout: JSON.stringify({ packages: [{ name: "dep", manifest_path: path.join(cwd, "dep", "Cargo.toml") }] }) };
      return { status: 0, stdout: `${JSON.stringify({ reason: "compiler-artifact", manifest_path: path.join(cwd, "core", "Cargo.toml"), target: { name: "core", kind: ["staticlib"] }, filenames: [staticlib] })}\n` };
    },
    xcodebuild: (command, args) => {
      headers.push(...readdirSync(args[args.indexOf("-headers") + 1]).sort());
      const slice = path.join(args.at(-1), "ios-arm64");
      mkdirSync(slice, { recursive: true });
      writeFileSync(path.join(args.at(-1), "Info.plist"), "plist");
      writeFileSync(path.join(slice, "libcore.a"), "lib");
      return { status: 0 };
    },
  });
  assert.deepEqual(headers, ["core.h", "dep.h"]);
  assert.deepEqual(seen, ["17.0", "17.0"]);
  assert.deepEqual(Object.keys(receipt.artifactHashes), ["ios-arm64"]);
  assert.equal(receipt.gitRevision, "abc");
  assert.equal(receipt.targetDirectory, path.join(cwd, "target"));
  assert.deepEqual(JSON.parse(readFileSync(path.join(out, "SOURCE_HASH.json"), "utf8")), receipt);
});

test("a config whose root leaves the git repository is refused before anything is built", () => {
  const cwd = configured();
  const git = () => ({ status: 0, stdout: `${path.join(cwd, "core")}\n` });
  const run = () => assert.fail("nothing may be built");
  assert.throws(() => stageXcframework(loadXcframeworkConfig(path.join(cwd, "xc.json")), { platform: "darwin", env: {}, log: () => {}, git, run }), /leaves the git repository/);
});

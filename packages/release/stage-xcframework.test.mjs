import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { parseStageXcframeworkArgs, stageXcframework } from "./stage-xcframework.mjs";

const argv = ["--crate", "core", "--targets", "aarch64-apple-ios", "--headers", "include", "--out", "Vendor/core.xcframework", "--features", "kws", "--require-symbol", "init", "--source", "core,include"];

function fixture() {
  const cwd = mkdtempSync(path.join(os.tmpdir(), "rightkit-xcframework-"));
  for (const [file, body] of [["core/Cargo.toml", "[package]\n"], ["include/core.h", "int init(void);\n"], ["libcore.a", "lib"]]) {
    mkdirSync(path.dirname(path.join(cwd, file)), { recursive: true });
    writeFileSync(path.join(cwd, file), body);
  }
  return cwd;
}

function stage(cwd, symbols, args = argv) {
  const built = [];
  const created = [];
  const message = { reason: "compiler-artifact", manifest_path: path.join(cwd, "core", "Cargo.toml"), target: { name: "core", kind: ["staticlib"] }, filenames: [path.join(cwd, "libcore.a")] };
  const result = stageXcframework(parseStageXcframeworkArgs(args), {
    cwd,
    platform: "darwin",
    log: () => {},
    run: (command, args) => { built.push(args); return { status: 0, stdout: `${JSON.stringify(message)}\n` }; },
    nm: () => ({ stdout: symbols }),
    xcodebuild: (command, args) => {
      created.push(args);
      const out = args.at(-1);
      mkdirSync(out, { recursive: true });
      writeFileSync(path.join(out, "Info.plist"), "plist");
      return { status: 0 };
    },
  });
  return { ...result, built, created };
}

test("stages without headers when none are named", () => {
  const cwd = fixture();
  const at = argv.indexOf("--headers");
  const withHeaders = stage(cwd, "0000 T _init\n");
  const without = stage(cwd, "0000 T _init\n", argv.toSpliced(at, 2));
  assert.ok(withHeaders.created[0].includes("-headers"));
  assert.match(withHeaders.receipt.headersSha256, /^[0-9a-f]{64}$/);
  assert.equal(without.created[0].includes("-headers"), false);
  assert.equal("headersSha256" in without.receipt, false);
});

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { engineDataDirArgs, sandboxOsRoots } from "./engine-sandbox.mjs";
import { main as macBundleVerify, verifyBundleContents } from "./mac-bundle-verify.mjs";
import { main as runtimeStage, prepareRuntime, stageVerifiedBinary } from "./runtime-stage.mjs";
import { generateTextNotices } from "./third-party-text-notices.mjs";

const temp = (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "runtime-stage-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
};
const write = (root, name, text) => {
  fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
  fs.writeFileSync(path.join(root, name), text);
};

test("text notices carry every listed text, and nothing is written when one is missing", (t) => {
  const root = temp(t);
  const config = { legal: { textNotices: { manifest: "m.json", licensesDir: "licenses", output: "OUT.txt", productName: "Sample" } } };
  write(root, "m.json", JSON.stringify({ components: [{ name: "lib", license_id: "MIT", license_file: "mit.txt" }] }));
  assert.throws(() => generateTextNotices({ appRoot: root, config }), /missing/);
  assert.equal(fs.existsSync(path.join(root, "OUT.txt")), false);
  write(root, "licenses/mit.txt", "\uFEFFMIT TEXT\n\n");
  generateTextNotices({ appRoot: root, config });
  const rule = "=".repeat(78);
  const out = fs.readFileSync(path.join(root, "OUT.txt"), "utf8");
  assert.ok(out.startsWith(`${rule}\nSample — Third-Party Software Licenses\n${rule}\n\nSample bundles`));
  assert.ok(out.endsWith("License:   MIT\n\nMIT TEXT\n\n"));
});

test("prepare runs the declared steps and refuses a stale file or a path outside the app", async (t) => {
  const root = temp(t);
  write(root, "stale/a", "x");
  const run = (steps) => prepareRuntime({ appRoot: root, platform: "mac", arch: "arm64", config: { runtimeStage: { prepare: { mac: steps } } } });
  await run([{ type: "remove", paths: ["stale"] }, { type: "writeJson", path: ".cache/c.json", value: { a: 1 } }]);
  assert.equal(fs.existsSync(path.join(root, "stale")), false);
  assert.equal(fs.readFileSync(path.join(root, ".cache/c.json"), "utf8"), '{\n  "a": 1\n}\n');
  write(root, "lib.dylib", "x");
  await assert.rejects(run([{ type: "refuse", path: "lib.dylib", reason: "not shipped" }]), /not shipped/);
  await assert.rejects(run([{ type: "remove", paths: ["../x"] }]), /inside the app/);
  await assert.rejects(run([{ type: "remove", paths: ["."] }]), /app root/);
  await assert.rejects(run([{ type: "hostArch", allow: ["x64"], reason: "x64 only" }]), /x64 only/);
});

test("a vendored program is copied only when it matches its pin and passes its checks", { skip: process.platform === "win32" }, (t) => {
  const root = temp(t);
  const script = "#!/bin/sh\necho \"config --enable-gpl\"\n";
  write(root, "vendor/tool-bin", script);
  const pin = createHash("sha256").update(script).digest("hex");
  write(root, "pins.json", JSON.stringify({ mac: { arm64: { file: "tool-bin", sha256: pin } } }));
  const spec = { pinFile: "pins.json", pinKey: "mac.arm64", sourceEnv: "TOOL_SRC", source: "vendor/{file}", output: ".cache/tool" };
  const stage = (checks) => stageVerifiedBinary({ appRoot: root, name: "tool", platform: "mac", env: {}, config: { runtimeStage: { binaries: { tool: { mac: { ...spec, checks } } } } } });
  assert.throws(() => stage([{ args: ["-v"], pattern: "--enable-gpl", forbid: true, reason: "GPL build" }]), /GPL build/);
  assert.throws(() => stage([{ args: ["-v"], pattern: "mp4", reason: "no mp4" }]), /no mp4/);
  assert.ok(fs.existsSync(stage([{ args: ["-v"], pattern: "config", reason: "no config" }])));
  write(root, "vendor/tool-bin", `${script} `);
  assert.throws(() => stage([]), /does not match/);
});

test("bundle contents: a required folder, a forbidden path and the presence of a program", (t) => {
  const app = path.join(temp(t), "A.app");
  write(app, "Contents/readme", "x");
  const config = { macBundleChecks: { arch: "arm64", directories: ["Contents/tree"] } };
  assert.throws(() => verifyBundleContents({ app, config, run: () => "text" }), /no folder/);
  fs.mkdirSync(path.join(app, "Contents/tree"));
  // A plain file is not a program: a bundle with none must not pass.
  assert.throws(() => verifyBundleContents({ app, config, run: () => "ASCII text" }), /no Mach-O/);
  assert.throws(() => verifyBundleContents({ app, config: { macBundleChecks: { arch: "arm64", absent: ["Contents/readme"] } } }), /must not carry/);
});

test("the engine sandbox keeps per-user folders inside the run folder", (t) => {
  const root = temp(t);
  const env = sandboxOsRoots({ DATA: path.join(root, "data") }, root);
  assert.ok(env.HOME.startsWith(root) && fs.statSync(env.LOCALAPPDATA).isDirectory());
  assert.deepEqual(engineDataDirArgs(env, "DATA"), ["--data-dir", path.join(root, "data")]);
  assert.throws(() => engineDataDirArgs({}, "DATA"), /needs DATA/);
});

test("both commands refuse a checkout the gate has not stored, before they touch it", async (t) => {
  const root = temp(t);
  write(root, "right-release.config.mjs", 'export default { runtimeStage: { prepare: { mac: [{ type: "mkdir", path: "made" }] } }, macBundleChecks: {} };\n');
  const config = path.join(root, "right-release.config.mjs");
  await assert.rejects(runtimeStage(["prepare", "--platform", "mac", "--config", config]), /right-release runtime-stage runs only in a git checkout/);
  assert.equal(fs.existsSync(path.join(root, "made")), false);
  await assert.rejects(macBundleVerify(["--app", "X.app", "--config", config], { platform: "darwin" }), /right-release mac-bundle-verify runs only in a git checkout/);
});

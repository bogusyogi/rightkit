import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { stageVerifiedBinary } from "./runtime-stage.mjs";

const temp = (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "runtime-stage-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
};
const write = (root, name, text) => {
  fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
  fs.writeFileSync(path.join(root, name), text);
};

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

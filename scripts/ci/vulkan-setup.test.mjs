import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { requiredShardCommands } from "./shards.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

const read = (file) => readFileSync(new URL("../../" + file, import.meta.url), "utf8");
const config = JSON.parse(read("ci/gate.config.json"));
const ci = parseYaml(read(".github/workflows/ci.yml"));
const publish = parseYaml(read(".github/workflows/publish.yml"));
const sdk = (step) => Boolean(step.env?.VULKAN_SDK_VERSION);
const pinned = publish.jobs.verify.steps.find(sdk);
const nativePublication = { platform: "win32", arch: "x64" };

for (const [job, prefix, gate, owners] of [
  ["shards-windows", "rust", "Gate shard", ["rightkit-tts", "rightkit-tts-qwen", "rightkit-tts-qwen-sys"]],
  ["closure-windows", "rust-check", "Dependent closure check", ["rightkit-tts"]],
]) test(`#2371 ${job} provisions the publisher's SDK only for tokens with Windows Vulkan commands`, () => {
  const steps = ci.jobs[job].steps;
  assert.equal(steps.filter(sdk).length, 1);
  const install = steps.find(sdk);
  assert.ok(steps.indexOf(install) < steps.findIndex((step) => step.name === gate));
  assert.equal(install.shell, pinned.shell);
  assert.deepEqual(install.env, pinned.env);
  assert.equal(install.run.trim(), pinned.run.trim() + '\n' + 'echo "VULKAN_SDK=C:/VulkanSDK/${VULKAN_SDK_VERSION}" >> "$GITHUB_ENV"');
  assert.match(install.run, /sha256sum --check --strict/);

  const tokens = Object.keys(config.rust).map((crate) => prefix + ":" + crate).filter((token) =>
    requiredShardCommands(token, { config, nativePublication }).some(({ command }) => /\bvulkan\b/.test(command)));
  assert.deepEqual(tokens.sort(), owners.map((crate) => prefix + ":" + crate));
  const conditions = tokens.map((token) => `contains(format(' {0} ', matrix.tokens), ' ${token} ')`);
  assert.equal(install.if, "${{ " + conditions.join(" || ") + " }}");
});

test("#2371 keeps Windows SDK provisioning off macOS and hygiene jobs", () => {
  const jobs = Object.keys(ci.jobs).filter((job) => ci.jobs[job].steps?.some(sdk));
  assert.deepEqual(jobs.sort(), ["closure-windows", "shards-windows"]);
});

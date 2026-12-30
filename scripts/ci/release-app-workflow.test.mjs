// release-app.yml signs and uploads private apps from a public repository. These are the rules it must keep.
import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";

const text = fs.readFileSync(new URL("../../.github/workflows/release-app.yml", import.meta.url), "utf8");
const flow = parseYaml(text);
const steps = flow.jobs.package.steps;
const secretsOf = (step) => [...JSON.stringify(step).matchAll(/secrets\.([A-Z0-9_]+)/g)].map((m) => m[1]);

test("only a person starts it, and it uploads only when told to", () => {
  assert.deepEqual(Object.keys(flow.on), ["workflow_dispatch"]);
  assert.equal(String(flow.on.workflow_dispatch.inputs.upload.default), "false");
  const applying = steps.filter((s) => JSON.stringify(s).includes("--apply"));
  assert.deepEqual(applying.map((s) => s.env.APPLY), ["${{ inputs.upload && '--apply' || '' }}"]);
  assert.equal(applying[0], steps.at(-1));
});

test("nothing of a private app is stored where the public can download it", () => {
  assert.doesNotMatch(text, /upload-artifact|actions\/cache|gh release (?:create|upload)/);
});

test("secrets go only to the step that uses them, in the protected environment", () => {
  assert.equal(flow.jobs.package.environment, "release");
  assert.deepEqual(flow.permissions, { contents: "read", "id-token": "write" });
  assert.doesNotMatch(text, /secrets\.AZURE_/, "Azure trusts this workflow's own identity; no key of it is stored");
  assert.deepEqual(secretsOf({ ...flow, jobs: { package: { ...flow.jobs.package, steps: [] } } }), []);
  const holders = steps.filter((s) => secretsOf(s).length > 0);
  assert.deepEqual(holders.map((s) => s.name ?? s.with.repository), [
    "${{ inputs.app }}", "Get the built app", "Install the Apple certificate in a temporary keychain", "Package for Mac", "Package for Windows",
    "Upload the release, or say what an upload would do",
  ]);
  for (const s of holders) assert.doesNotMatch(s.run ?? "", /secrets\.|pnpm install|curl/, s.name);
  assert.deepEqual(secretsOf(steps.at(-1)).sort(), ["APP_REPO_TOKEN", "CLOUDFLARE_API_TOKEN", "RIGHTAPPS_RELEASE_TOKEN"]);
});

test("a run script gets what the person typed as a variable, never as text of the script", () => {
  for (const s of steps) assert.doesNotMatch(s.run ?? "", /\$\{\{/, s.name);
});

test("the built app is the archive the person named, from a draft for that commit", () => {
  for (const system of ["mac", "windows"]) assert.equal(flow.on.workflow_dispatch.inputs[`${system}_sha256`].default, "");
  assert.match(steps[0].run, /\$BUILT_SHA256" =~ \^\[0-9a-f\]\{64\}\$/);
  const run = steps.find((s) => s.name === "Get the built app").run;
  const order = ["isDraft and .targetCommitish == $commit", "gh release download", "sha256sum --check --strict", "tar -xzf"].map((part) => run.indexOf(part));
  assert.ok(order[0] >= 0 && order.every((at, n) => n === 0 || at > order[n - 1]), String(order));
});

test("no code of the app's packages is installed or run; the Tauri CLI is a pinned download", () => {
  assert.doesNotMatch(text, /pnpm|setup-node|npm install|yarn/);
  const run = steps.find((s) => s.name === "Install the pinned Tauri CLI").run;
  assert.match(run, /releases\/download\/tauri-cli-v\d+\.\d+\.\d+\/[\s\S]*[0-9a-f]{64} {2}\$file" \| sha256sum --check --strict[\s\S]*RIGHT_PACKAGE_TAURI_BIN=/);
});

import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";

const workflow = ".github/workflows/ci.yml";
const read = (file) => fs.readFileSync(new URL("../../" + file, import.meta.url));

test("#2337 a slow static check can use more than half the Rust allowance without skipping tests", () => {
  const jobs = parseYaml(read(workflow).toString()).jobs;
  for (const name of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) {
    const steps = jobs[name].steps.filter((step) => step.run?.includes("scripts/ci/gate.mjs"));
    assert.equal(steps.length, 1);
    const [gate] = steps;
    assert.equal(gate.if, undefined);
    assert.equal(gate.env.RK_NATIVE_PHASE, undefined);
    assert.equal(gate["continue-on-error"], undefined);
    assert.equal(gate.env.RK_SCANS_JOB_RESULT, "${{ needs.hygiene.result }}");
    assert.ok(gate.run.includes(name.startsWith("closure") ? "--steps closure " : "--steps test "));
  }
});

import { matrixMaxParallel, planHost, parseSelectTokens, requiredShardCommands, evidenceVerdict } from "./shards.mjs";

for (const host of ["windows", "macos"]) test("#2337 " + host + " agent-server reports static checks and tests separately, preserving every command once", () => {
  const server = "rightkit-agent-server";
  const config = JSON.parse(read("ci/gate.config.json"));
  const rust = [server, "rightkit-terminal-ui"];
  const options = { host, label: host, config, universe: { rust },
    selection: { rust: { test: rust, check: [] } }, maxJobs: matrixMaxParallel(parseYaml(read(workflow).toString()), host) };
  const nativePublication = host === "windows" ? { platform: "win32", arch: "x64" } : { platform: "darwin", arch: "arm64" };
  const commands = (tokens) => requiredShardCommands(tokens, { config, nativePublication });
  const jobs = planHost(options).shards;
  const runtime = jobs.find((j) => j.tokens === "rust-runtime:" + server);
  const checks = jobs.find((j) => j.tokens.includes("rust-static:" + server));
  assert.ok(runtime && checks && runtime.cacheKey !== checks.cacheKey);
  assert.deepEqual(commands(runtime.tokens).map((c) => c.command.split(" ")[1]), ["test"]);
  assert.equal(commands(checks.tokens).filter((c) => c.unit === "rust:" + server).length, 8);
  const signatures = (rows) => rows.map((r) => JSON.stringify(r)).sort();
  assert.deepEqual(signatures(jobs.flatMap((j) => commands(j.tokens))), signatures(commands(rust.map((c) => "rust:" + c).join(" "))));
  for (const [job, part] of [[runtime, "runtime"], [checks, "static"]]) {
    const selected = parseSelectTokens(job.tokens, { rust });
    assert.equal(selected.rust[part], server);
    const expected = [{ artifact: job.id, tokens: job.tokens, commands: commands(job.tokens) }];
    assert.equal(evidenceVerdict(expected, {}, "sha").ok, false);
    assert.throws(() => parseSelectTokens(job.tokens + " rust:" + server, { rust }));
  }
  assert.throws(() => parseSelectTokens("rust-static:rightkit-terminal-ui", { rust }));
  assert.ok(planHost({ ...options, maxJobs: { shards: 3, closure: 3 } }).shards.every((j) => !/rust-(static|runtime):/.test(j.tokens)));
});

// Imported by repository rules. Keep this module independent from the managed
// entry point so loading the gate cannot await its own ES module evaluation.
import fs from "node:fs";
import path from "node:path";
import { parseYaml } from "./workflow-yaml.mjs";
import { gateStartEstimate } from "./shards.mjs";

const read = (dir, file) => fs.readFileSync(path.join(dir, file), "utf8");
const workflowDir = ".github/workflows/";
const inventory = "docs/GATE-PREFLIGHT.md";

export function compareJobs(markdown, workflows) {
  const documented = new Set();
  const actual = new Set();
  const errors = [];
  for (const row of markdown.split("\n")) {
    const [, name, jobs, early, hosted] = row.split("|").map((s) => s.trim());
    if (!/\.ya?ml$/.test(name)) continue;
    if (!jobs || !early || !hosted) errors.push(`incomplete preflight disposition for ${name}`);
    for (const job of (jobs ?? "").split(/,\s*/)) {
      const key = `${name}/${job}`;
      if (documented.has(key)) errors.push(`duplicate disposition for ${key}`);
      documented.add(key);
    }
  }
  for (const [name, workflow] of workflows) {
    for (const job of Object.keys(workflow.jobs ?? {})) actual.add(`${name}/${job}`);
  }
  for (const key of actual) if (!documented.has(key)) errors.push(`unclassified job ${key}`);
  for (const key of documented) if (!actual.has(key)) errors.push(`obsolete job ${key}`);
  return errors;
}

export function checkPins(launcher, generator, proof) {
  const expected = /export const GATE_COMMIT\s*=\s*"([0-9a-f]{40})"/.exec(launcher)?.[1];
  if (!expected) return ["missing launcher commit"];
  const generatorPin = /export const RUSTRIGHT_GATE\s*=\s*Object.freeze\(\{[^}]*?commit:\s*"([0-9a-f]{40})"/s.exec(generator)?.[1];
  const problems = generatorPin === expected ? [] : ["app generator and launcher pins differ"];
  for (const id of ["candidate-admission", "packaged-launcher", "qualified"]) {
    const job = proof?.jobs?.[id];
    if (job?.env?.RUSTRIGHT !== expected) problems.push(`${id} and launcher pins differ`);
    for (const step of job?.steps ?? []) {
      for (const [, pin] of (step.run ?? "").matchAll(/-X main\.commit=([0-9a-f]{40})/g)) {
        if (pin !== expected) problems.push(`${id} binary embeds a different engine commit`);
      }
    }
  }
  return problems;
}

export function ciContract({ root: dir, files }) {
  if (!files.includes("scripts/preflight.mjs")) return [];
  const workflows = new Map(files.filter((file) => file.startsWith(workflowDir) && /\.ya?ml$/.test(file))
    .map((file) => [file.slice(workflowDir.length), parseYaml(read(dir, file))]));
  const problems = compareJobs(read(dir, inventory), workflows);
  const ci = workflows.get("ci.yml");
  if (Object.keys(ci?.on ?? {}).join() !== "workflow_dispatch") problems.push("ci.yml requires dispatch only");
  if (gateStartEstimate(ci).total > 60) problems.push("CI exceeds the 60 minute gate start budget");
  problems.push(...checkPins(read(dir, "packages/release/gate/gate-pin.mjs"), read(dir, "packages/ci/manifest.mjs"), workflows.get("r22-qualification-proof.yml")));
  return problems.map((problem) => ({ problem, fix: `reconcile the workflows, engine pins and ${inventory}` }));
}

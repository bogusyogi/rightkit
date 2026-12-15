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
  const isCommit = (value) => typeof value === "string" && /^[0-9a-f]{40}$/.test(value);
  const sourceDir = "rustright/qualification-gate/src", previousDir = "rustright-previous/qualification-gate/src";
  for (const id of ["candidate-admission", "packaged-launcher", "qualified"]) {
    const job = proof?.jobs?.[id];
    if (job?.env?.RUSTRIGHT !== expected) problems.push(`${id} and launcher pins differ`);
    const checkouts = new Map();
    for (const step of job?.steps ?? []) {
      const env = { ...proof?.env, ...job.env, ...step.env };
      if (Object.hasOwn(step.env ?? {}, "RUSTRIGHT") && step.env.RUSTRIGHT !== expected) {
        problems.push(`${id} step overrides the launcher engine pin`);
      }
      if (Object.hasOwn(step.env ?? {}, "PREVIOUS_ENGINE") && step.env.PREVIOUS_ENGINE !== job.env?.PREVIOUS_ENGINE) {
        problems.push(`${id} step overrides the previous engine pin`);
      }
      if (String(step.uses ?? "").startsWith("actions/checkout@") && step.with?.repository === "bogusyogi/rustright") {
        const location = path.posix.normalize(String(step.with.path ?? ""));
        const variable = /^\$\{\{\s*env\.(RUSTRIGHT|PREVIOUS_ENGINE)\s*\}\}$/.exec(String(step.with.ref ?? ""))?.[1];
        const pin = variable ? env[variable] : step.with.ref;
        const previous = id === "packaged-launcher" && location === "rustright-previous" && variable === "PREVIOUS_ENGINE" &&
          isCommit(job.env?.PREVIOUS_ENGINE) && pin === job.env.PREVIOUS_ENGINE && pin !== expected;
        const current = location === "rustright" && pin === expected;
        if (!previous && !current) problems.push(`${id} RustRight source checkout is not bound to its engine pin`);
        checkouts.set(location, { pin, previous, current });
      }
      const script = String(step.run ?? "");
      const embeds = [...script.matchAll(/-X[ \t]+main\.commit=([^\s"'`;]+)/g)];
      if ([...script.matchAll(/-X[ \t]+main\.commit=/g)].length !== embeds.length) {
        problems.push(`${id} binary embeds an empty or unbound engine commit`);
      }
      // This contract accepts the workflow's explicit environment bindings,
      // not shell-computed pins. Do not try to interpret arbitrary shell.
      if ((embeds.length || /\bGITHUB_ENV\b/.test(script)) &&
          (/\b(?:RUSTRIGHT|PREVIOUS_ENGINE)\s*=/.test(script) || /\b(?:unset|read)\s+(?:RUSTRIGHT|PREVIOUS_ENGINE)\b/.test(script))) {
        problems.push(`${id} shell rebinds an engine pin`);
      }
      for (const match of embeds) {
        const token = match[1];
        const variable = /^\$(?:\{(RUSTRIGHT|PREVIOUS_ENGINE)\}|(RUSTRIGHT|PREVIOUS_ENGINE))$/.exec(token);
        const name = variable?.[1] ?? variable?.[2];
        const pin = name ? env[name] : token;
        const directory = path.posix.normalize(String(step["working-directory"] ?? job.defaults?.run?.["working-directory"] ?? proof.defaults?.run?.["working-directory"] ?? ""));
        const prefix = script.slice(script.lastIndexOf("\n", match.index) + 1, match.index);
        // A dollar inside single quotes is literal text, not the env pin.
        const expanded = !name || /-ldflags[ \t]+"[^"]*$/.test(prefix);
        const previous = name === "PREVIOUS_ENGINE" && id === "packaged-launcher" && directory === previousDir &&
          checkouts.get("rustright-previous")?.previous && pin === job.env?.PREVIOUS_ENGINE;
        const current = name !== "PREVIOUS_ENGINE" && directory === sourceDir && checkouts.get("rustright")?.current && pin === expected;
        if (!isCommit(pin) || !expanded || (!previous && !current)) {
          problems.push(`${id} binary embeds a different or unbound engine commit`);
        }
      }
      for (const line of script.split("\n")) {
        if (/\bgo[ \t]+build\b/.test(line) && !/-X[ \t]+main\.commit=/.test(line)) {
          problems.push(`${id} binary build has no bound engine commit`);
        }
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

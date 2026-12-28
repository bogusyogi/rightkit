#!/usr/bin/env node
// Final aggregate consumes exact plan counts plus reports from every planned shard.
import fs from "node:fs";
import path from "node:path";
import { evidenceVerdict, summaryVerdict } from "./shards.mjs";

try {
  const needs = JSON.parse(process.env.NEEDS ?? "");
  const outputs = needs.plan?.outputs ?? {};
  // ci.yml sets RK_FAMILY=shards and ci-closure.yml RK_FAMILY=closure; unset asks for both, so a lost setting fails.
  const only = process.env.RK_FAMILY ?? "";
  if (!["", "shards", "closure"].includes(only)) throw new Error(`RK_FAMILY is shards or closure, not ${only}`);
  const families = [["shards", "shard"], ["closure", "closure"]].filter(([family]) => !only || family === only);
  const counts = {};
  for (const host of ["windows", "macos"]) {
    for (const [family, key] of families) {
      const value = outputs[`${host}_${key}_count`];
      counts[`${family}-${host}`] = /^\d+$/.test(value ?? "") ? Number(value) : NaN;
    }
  }
  const required = ["private-repo-guard", "plan", "hygiene", ...(only === "closure" ? [] : ["ownership", "scans"])];
  // Compile baselines prove host work only; ownership and scans still block overall CI below.
  const compileRequired = ["private-repo-guard", "plan", "hygiene"];
  const aggregate = summaryVerdict(needs, { required, counts });
  // The plan job hands its evidence plan over as a file (EVIDENCE_PLAN, from the ci-plan artifact): as a job output it can
  // exceed the 128 KiB a single environment string may hold. An `evidence` output, where one is given, still counts.
  const expected = JSON.parse(outputs.evidence ?? (process.env.EVIDENCE_PLAN ? fs.readFileSync(process.env.EVIDENCE_PLAN, "utf8") : "null"));
  if (!Array.isArray(expected) || expected.length !== Object.values(counts).reduce((sum, count) => sum + count, 0)) throw new Error("evidence plan does not match planned matrix counts");
  for (const host of ["windows", "macos"]) {
    const planned = (step) => expected.filter((job) => job.host === host && job.steps === step).length;
    if (planned("test") !== (counts[`shards-${host}`] ?? 0) || planned("closure") !== (counts[`closure-${host}`] ?? 0)) throw new Error(`${host}: evidence plan does not match shard counts`);
  }
  const reports = {};
  if (Array.isArray(expected)) for (const job of expected) {
    if (!/^qa-evidence-[a-z0-9-]+$/.test(job.artifact ?? "")) throw new Error("invalid evidence artifact name");
    try { reports[job.artifact] = JSON.parse(fs.readFileSync(path.join(process.env.EVIDENCE_DIR ?? "ci-evidence", job.artifact, "summary.json"), "utf8")); } catch { /* verdict names missing reports */ }
  }
  const evidence = evidenceVerdict(expected, reports, process.env.GITHUB_SHA);
  for (const host of ["windows", "macos"]) {
    const keys = [...compileRequired, ...families.map(([family]) => `${family}-${host}`)];
    const hostNeeds = Object.fromEntries(keys.map((key) => [key, needs[key]]));
    const hostCounts = Object.fromEntries(Object.entries(counts).filter(([key]) => key.endsWith(`-${host}`)));
    const jobs = summaryVerdict(hostNeeds, { required: compileRequired, counts: hostCounts });
    const proof = evidenceVerdict(expected.filter((job) => job.host === host), reports, process.env.GITHUB_SHA);
    if (process.env.GITHUB_OUTPUT) fs.appendFileSync(process.env.GITHUB_OUTPUT, `${host}_green=${jobs.ok && proof.ok}\n`);
  }
  for (const [name, job] of Object.entries(needs)) console.log(`${name}: ${job?.result}`);
  if (!aggregate.ok || !evidence.ok) throw new Error([...aggregate.failures, ...evidence.failures].join(", "));
  console.log(`ci-summary: every required job passed; ${expected.length} shard reports match this plan`);
} catch (error) { console.error(`ci-summary: ${error.message}`); process.exit(1); }

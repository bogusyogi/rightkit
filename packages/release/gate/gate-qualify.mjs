// R2.2 step 6: qualification asks the RustRight gate for the commit's Class A, Class B and tests, instead of running
// them itself through the old broker. The gate's answer is turned back into the local scan record qualification has
// always sealed: one row per planned row, its ending read from the gate's own check or job step, never assumed.
import fs from "node:fs";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import { locateGate } from "./go-door.mjs";

const PASSED = new Set(["pass", "cached"]);
const parse = (text) => { try { return JSON.parse(String(text ?? "").trim()); } catch { const last = String(text ?? "").split(/\r?\n/).reverse().find((l) => l.trim().startsWith("{")); try { return last ? JSON.parse(last) : null; } catch { return null; } } };

/** The gate that qualifies on this host, named the way the record names its runner. */
export function gateIdentity({ env = process.env, readFile = fs.readFileSync, locate = locateGate } = {}) {
  const gate = locate({ env });
  if (!gate) return null;
  return { name: "rustright-gate", client: String(gate).replaceAll("\\", "/"), sha256: crypto.createHash("sha256").update(readFile(gate)).digest("hex") };
}

/** Ask the running gate service for the commit up to a stage (build: Class A, Class B, tests; package: also each
 * crate's verified pack) and wait for every job. */
export function runGateBuild({ gate, repo, commit, to = "build", env = process.env, spawn = spawnSync, timeoutS = 86400 }) {
  const opts = { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true };
  const asked = spawn(gate, ["run", repo, "--to", to, "--commit", commit, "--json"], opts);
  if (asked.error) return { error: `the gate could not be started (${asked.error.code ?? asked.error.message})` };
  const reply = parse(asked.stdout);
  if (!reply) return { error: `the gate gave no answer (exit ${asked.status})` };
  if (reply.commit && reply.commit !== commit) return { error: `the gate answered for ${String(reply.commit).slice(0, 12)}, not ${commit.slice(0, 12)}` };
  const jobs = (Array.isArray(reply.jobs) ? reply.jobs : []).filter((j) => j?.job);
  const results = [];
  if (jobs.length) {
    spawn(gate, ["wait", ...jobs.map((j) => j.job), "--timeout", String(timeoutS)], opts);
    for (const j of jobs) results.push({ workspace: j.workspace, result: parse(spawn(gate, ["status", j.job, "--json"], opts).stdout) });
  }
  return { reply, results };
}

/** One row per carried planned row, with the ending the gate gave it. */
export function gateScanResult({ carried, reply, results }) {
  const checks = new Map((reply?.class_a?.checks ?? []).map((c) => [c.id, c.status]));
  const cachedWorkspaces = new Set(Array.isArray(reply?.cached) ? reply.cached : []);
  const stepStatus = new Map();
  for (const { workspace, result } of results ?? []) for (const s of result?.steps ?? []) stepStatus.set(`${workspace}\0${s.cmd}`, s.status);
  const scans = carried.map((row) => {
    if (row.class === "A") {
      const status = checks.get(row.check);
      return { id: row.id, class: "A", command: `right-release scan ${row.check}`, status: PASSED.has(status) ? "pass" : status ?? "not-run" };
    }
    const endings = row.cmds.map((cmd) => (cachedWorkspaces.has(row.workspace) ? "cached" : stepStatus.get(`${row.workspace}\0${cmd}`) ?? "not-run"));
    const status = endings.every((e) => PASSED.has(e)) ? "pass" : endings.find((e) => e === "fail") ?? endings.find((e) => !PASSED.has(e));
    return { id: row.id, class: "B", command: row.cmds.join(" && "), status };
  });
  const complete = scans.every((s) => s.status !== "not-run");
  return { ok: complete && scans.every((s) => s.status === "pass") && reply?.class_a?.status === "pass", complete, classes: ["A", "B"], deferred: [], inputDigest: null, scans };
}

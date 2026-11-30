import { existsSync } from "node:fs";
import path from "node:path";
import { runCargoSync } from "./managed-cargo.mjs";

const isInside = (root, target) => {
  const relative = path.relative(root, target);
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
};

export function cargoAuditWorkdirs(config, root, { exists = existsSync } = {}) {
  const declared = config?.deps?.cargoWorkdirs;
  if (declared === undefined) return [];
  if (!Array.isArray(declared) || declared.some((item) => typeof item !== "string" || !item.trim())) {
    throw new Error("deps.cargoWorkdirs must be a list of app-relative folders");
  }
  const seen = new Set();
  const workdirs = [];
  for (const rel of declared) {
    const normalized = rel.replaceAll("\\", "/");
    if (path.isAbsolute(rel) || /^[A-Za-z]:/.test(rel) || normalized.split("/").includes("..")) {
      throw new Error(`deps.cargoWorkdirs entry must be relative and stay inside the app: ${rel}`);
    }
    const cwd = path.resolve(root, normalized);
    if (!isInside(root, cwd)) throw new Error(`deps.cargoWorkdirs entry must stay inside the app: ${rel}`);
    if (seen.has(cwd)) continue;
    seen.add(cwd);
    if (!exists(path.join(cwd, "Cargo.lock"))) throw new Error(`deps.cargoWorkdirs entry ${rel} has no Cargo.lock (${path.join(cwd, "Cargo.lock")}); an unlocked workspace cannot be audited`);
    workdirs.push({ rel, cwd });
  }
  return workdirs;
}

export function runCargoAudits(workdirs, { run = runCargoSync, log = console.log, env = process.env } = {}) {
  const failures = [];
  for (const { rel, cwd } of workdirs) {
    log(`\n> cargo audit  (${cwd})`);
    const result = run(["audit"], { cwd, env, stdio: "inherit" });
    if (result?.error) failures.push(`${rel}: cargo audit could not start (${result.error.message})`);
    else if (result?.status !== 0) failures.push(`${rel}: cargo audit exited ${result?.status ?? "without status"}`);
  }
  return { failures };
}

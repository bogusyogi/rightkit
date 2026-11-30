import { readFileSync } from "node:fs";
import { spawnSync } from "./background-process.mjs";
import { canonicalRepositoryIdentity } from "./ownership-approval.mjs";
import { isSnapshotSource } from "./release-source-identity.mjs";

export const UNBOUND_ADVICE_CHECKS = Object.freeze(new Set(["rightkit-cargo-contract", "cargo-profile-contract", "qa-adoption"]));
export const UNBOUND_ADVICE_GATES = Object.freeze(new Set(["switch-inventory", "switch-inventory-missing", "source-switch-roots", "source-switch-prepare", "release-switches"]));

let shipped;
function shippedList() {
  if (shipped === undefined) {
    try { const data = JSON.parse(readFileSync(new URL("./ownership-advise-only.json", import.meta.url), "utf8")); shipped = Array.isArray(data?.repositories) ? data.repositories : []; }
    catch { shipped = []; }
  }
  return shipped;
}

export function unboundEntry(repositoryIdentity, list = shippedList()) {
  if (!repositoryIdentity) return null;
  return list.find((entry) => entry?.repositoryIdentity === repositoryIdentity && typeof entry.ratifiedBy === "string" && entry.ratifiedBy.trim()) ?? null;
}

export function unboundRepository({ root, source = null, git = spawnSync, list } = {}) {
  const from = source && isSnapshotSource(source) ? source.checkout : root;
  if (!from) return null;
  const origin = git("git", ["-C", from, "remote", "get-url", "origin"], { encoding: "utf8", windowsHide: true, maxBuffer: 4 * 1024 * 1024 });
  if (origin?.status !== 0) return null;
  let identity;
  try { identity = canonicalRepositoryIdentity(String(origin.stdout ?? "").trim()); } catch { return null; }
  const entry = unboundEntry(identity, list);
  return entry ? { ...entry, repositoryIdentity: identity } : null;
}

// Unit admission (W1 blocker 1, decided by Adrian on 7 December 2026): "rightkit-ownership.json is the
// one admission source. A unit's manifest metadata is optional and, where present, is checked against it
// and never admits a unit on its own."
//
// A unit is a crate (crates/<dir>/Cargo.toml with a [package]) or an npm package (packages/<dir>/package.json).
// It is admitted by its own rightkit-ownership.json: valid JSON, `package` equal to the manifest name, and at
// least one capability with a `capability` and a `summary` (packages/release declares itself in
// ownership-declaration.json, since its rightkit-ownership.json is the catalog generated from every declaration). Manifest metadata ([package.metadata.rightkit],
// package.json `rightkit`) is optional; where it is present it may not carry an admission or ownership key,
// and it admits nothing when the ownership file is missing. Files only: no compile, network or git.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { parse as parseToml } from "smol-toml";

export const OWNERSHIP_FILE = "rightkit-ownership.json";
/** packages/release holds the generated catalog under OWNERSHIP_FILE; its own declaration has this name. */
export const RELEASE_DECLARATION_FILE = "ownership-declaration.json";
/** Keys that would make manifest metadata a second admission source. */
export const ADMISSION_KEYS = Object.freeze(["admission", "admitted", "ownership", "owner", "owners", "capability", "capabilities", "package"]);

function dirsUnder(root, parent) {
  const full = path.join(root, parent);
  if (!existsSync(full)) return [];
  return readdirSync(full, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && !entry.name.startsWith("."))
    .map((entry) => `${parent}/${entry.name}`)
    .sort();
}

/** The units of a repository: { dir, manifest, ecosystem, name, metadata }. A manifest that cannot be read is a finding. */
export function units(root) {
  const out = [];
  const findings = [];
  for (const dir of dirsUnder(root, "crates")) {
    const manifest = `${dir}/Cargo.toml`;
    if (!existsSync(path.join(root, manifest))) continue;
    let parsed;
    try { parsed = parseToml(readFileSync(path.join(root, manifest), "utf8")); } catch (error) {
      findings.push({ kind: "manifest-unreadable", file: manifest, message: error.message });
      continue;
    }
    if (!parsed.package?.name) continue; // a workspace-only manifest is not a unit
    out.push({ dir, manifest, ecosystem: "cargo", name: parsed.package.name, metadata: parsed.package.metadata?.rightkit });
  }
  for (const dir of dirsUnder(root, "packages")) {
    const manifest = `${dir}/package.json`;
    if (!existsSync(path.join(root, manifest))) continue;
    let parsed;
    try { parsed = JSON.parse(readFileSync(path.join(root, manifest), "utf8")); } catch (error) {
      findings.push({ kind: "manifest-unreadable", file: manifest, message: error.message });
      continue;
    }
    if (typeof parsed.name !== "string" || !parsed.name) continue;
    out.push({ dir, manifest, ecosystem: "npm", name: parsed.name, metadata: parsed.rightkit });
  }
  return { units: out, findings };
}

/** Check every unit against its ownership file. Returns { units, findings }. */
export function checkAdmission(root) {
  const { units: list, findings } = units(root);
  for (const unit of list) {
    const file = `${unit.dir}/${unit.dir === "packages/release" ? RELEASE_DECLARATION_FILE : OWNERSHIP_FILE}`;
    if (unit.metadata !== undefined) {
      if (unit.metadata === null || typeof unit.metadata !== "object" || Array.isArray(unit.metadata)) {
        findings.push({ kind: "metadata-shape", file: unit.manifest, unit: unit.name, message: "manifest rightkit metadata must be a table/object" });
      } else {
        for (const key of Object.keys(unit.metadata)) {
          if (ADMISSION_KEYS.includes(key)) {
            findings.push({ kind: "metadata-admission-key", file: unit.manifest, unit: unit.name, message: `manifest rightkit metadata names \`${key}\`; admission and ownership live only in ${OWNERSHIP_FILE}` });
          }
        }
      }
    }
    if (!existsSync(path.join(root, file))) {
      findings.push({ kind: "ownership-missing", file, unit: unit.name, message: unit.metadata !== undefined
        ? `no ${OWNERSHIP_FILE}; manifest metadata is present but never admits a unit`
        : `no ${OWNERSHIP_FILE}; the unit is not admitted` });
      continue;
    }
    let doc;
    try { doc = JSON.parse(readFileSync(path.join(root, file), "utf8")); } catch (error) {
      findings.push({ kind: "ownership-unreadable", file, unit: unit.name, message: error.message });
      continue;
    }
    if (doc?.package !== unit.name) {
      findings.push({ kind: "ownership-name", file, unit: unit.name, message: `package is ${JSON.stringify(doc?.package)}, manifest name is ${JSON.stringify(unit.name)}` });
    }
    const caps = Array.isArray(doc?.capabilities) ? doc.capabilities : [];
    if (!caps.length) findings.push({ kind: "ownership-no-capability", file, unit: unit.name, message: "capabilities must list at least one capability" });
    caps.forEach((cap, index) => {
      if (typeof cap?.capability !== "string" || !cap.capability || typeof cap?.summary !== "string" || !cap.summary) {
        findings.push({ kind: "ownership-capability-shape", file, unit: unit.name, message: `capabilities[${index}] needs a capability and a summary` });
      }
    });
  }
  return { units: list, findings };
}

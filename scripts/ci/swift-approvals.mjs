// The reviewed Swift artifacts that publish-swift.yml may upload (ci/approved-artifacts.json).
import fs from "node:fs";
import path from "node:path";

export const REPOSITORY = "bogusyogi/rightkit";
export const APPROVED_ENTRY_KEYS = ["name", "registry", "reviewRef", "reviewer", "sha256", "version"];
export const APPROVED_REGISTRIES = ["npm", "crates", "swift"];
const SHA256_HEX = /^[0-9a-f]{64}$/;
const SEMVER_PLAIN = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
/** Read and validate the approved-artifacts file. Returns { entries, problems }; any defect is a problem (fail closed). */
export function loadApprovedArtifacts(file) {
  if (typeof file !== "string" || !file) return { entries: [], problems: ["no approved-artifacts file was provided; an upload needs ci/approved-artifacts.json from the dispatched commit"] };
  if (!fs.existsSync(file)) return { entries: [], problems: [`approved-artifacts file ${path.basename(file)} is missing; no artifact is reviewer-approved`] };
  let doc;
  try { doc = JSON.parse(fs.readFileSync(file, "utf8")); } catch { return { entries: [], problems: ["approved-artifacts file is not JSON"] }; }
  const problems = [];
  if (!doc || typeof doc !== "object" || Array.isArray(doc)) return { entries: [], problems: ["approved-artifacts file is not an object"] };
  const expectedKeys = doc.schema === 2 ? ["artifacts", "candidates", "schema"] : ["artifacts", "schema"];
  if (JSON.stringify(Object.keys(doc).sort()) !== JSON.stringify(expectedKeys)) problems.push(`approved-artifacts file must hold exactly the keys ${expectedKeys.join(", ")}`);
  if (doc.schema !== 1 && doc.schema !== 2) problems.push(`approved-artifacts schema ${JSON.stringify(doc.schema)} is not 1 or 2`);
  if (doc.schema === 2 && !Array.isArray(doc.candidates)) problems.push("approved-artifacts.candidates is not a list");
  if (!Array.isArray(doc.artifacts)) return { entries: [], problems: [...problems, "approved-artifacts.artifacts is not a list"] };
  const entries = []; const seen = new Set();
  doc.artifacts.forEach((entry, i) => {
    const at = `approved-artifacts entry ${i}`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) { problems.push(`${at} is not an object`); return; }
    const keys = Object.keys(entry).sort();
    if (JSON.stringify(keys) !== JSON.stringify(APPROVED_ENTRY_KEYS)) { problems.push(`${at} must hold exactly the keys ${APPROVED_ENTRY_KEYS.join(", ")}`); return; }
    const text = (v) => typeof v === "string" && v.trim() !== "" && v === v.trim();
    if (!APPROVED_REGISTRIES.includes(entry.registry)) problems.push(`${at}: registry must be npm, crates or swift`);
    if (!text(entry.name)) problems.push(`${at}: name must be a non-empty string`);
    if (!SEMVER_PLAIN.test(entry.version ?? "")) problems.push(`${at}: version must be a plain MAJOR.MINOR.PATCH`);
    if (!SHA256_HEX.test(entry.sha256 ?? "")) problems.push(`${at}: sha256 must be 64 lowercase hex characters`);
    if (!text(entry.reviewer)) problems.push(`${at}: reviewer must be a non-empty string`);
    if (!text(entry.reviewRef)) problems.push(`${at}: reviewRef must be a non-empty string`);
    const id = `${entry.registry}\u0000${entry.name}\u0000${entry.version}`;
    if (seen.has(id)) problems.push(`${at}: ${entry.registry} ${entry.name}@${entry.version} is approved twice`);
    seen.add(id);
    entries.push(entry);
  });
  return { entries, problems };
}

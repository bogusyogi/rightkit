import { readFileSync } from "node:fs";
import path from "node:path";
import { fileEvidence } from "./macos-file-evidence.mjs";
import { readBackMacPolicy } from "./mac-signed-policy.mjs";
import { CODESIGN_OPTION_FLAGS } from "./mac-signing-matrix.mjs";

export const SIGN_MANIFEST_SCHEMA = 1;

export function codesignOptionsValue({ hardenedRuntime = true, options = [] } = {}) {
  return [...(hardenedRuntime ? ["runtime"] : []), ...options.filter((item) => item !== "runtime")].join(",");
}

const IDENTIFIER_PATTERN = /^[A-Za-z0-9][A-Za-z0-9.-]{0,254}$/;

export function validateCodesignIdentifier(identifier, label = "codesign identifier") {
  if (typeof identifier !== "string" || !IDENTIFIER_PATTERN.test(identifier)) {
    throw Object.assign(new Error(`${label} must be 1-255 characters of letters, digits, '.' and '-', starting with a letter or digit: ${JSON.stringify(identifier)}`), { code: "MAC_SIGN_IDENTIFIER_INVALID" });
  }
  return identifier;
}

export function macCodesignArgs({ file, identity, entitlements, hardenedRuntime, options, identifier }) {
  const flags = codesignOptionsValue({ hardenedRuntime, options });
  if (identifier !== undefined) validateCodesignIdentifier(identifier);
  return ["--force", ...(flags ? ["--options", flags] : []), "--timestamp",
    ...(identifier !== undefined ? ["--identifier", identifier] : []), "--sign", identity,
    ...(entitlements ? ["--entitlements", path.resolve(entitlements)] : []), file];
}

export function parseSignManifest(text) {
  let manifest;
  try { manifest = JSON.parse(text); } catch { throw new Error("signing manifest is not valid JSON"); }
  if (manifest?.schema !== SIGN_MANIFEST_SCHEMA || !Array.isArray(manifest.entries) || !manifest.entries.length) throw new Error(`signing manifest must be { schema: ${SIGN_MANIFEST_SCHEMA}, entries: [...] } with at least one entry`);
  return manifest.entries.map((entry, index) => {
    const label = `signing manifest entry ${index}`;
    if (!entry || typeof entry.file !== "string" || !path.isAbsolute(entry.file)) throw new Error(`${label}: file must be an absolute path`);
    if (entry.entitlements !== undefined && (typeof entry.entitlements !== "string" || !path.isAbsolute(entry.entitlements))) throw new Error(`${label}: entitlements must be an absolute path`);
    if (entry.options !== undefined && (!Array.isArray(entry.options) || entry.options.some((item) => !CODESIGN_OPTION_FLAGS.includes(item)))) throw new Error(`${label}: options must be codesign option names (${CODESIGN_OPTION_FLAGS.join(", ")})`);
    if (entry.hardenedRuntime !== undefined && typeof entry.hardenedRuntime !== "boolean") throw new Error(`${label}: hardenedRuntime must be a boolean`);
    if (entry.identifier !== undefined) validateCodesignIdentifier(entry.identifier, `${label}: identifier`);
    return { file: entry.file, ...(entry.identifier !== undefined ? { identifier: entry.identifier } : {}), ...(entry.entitlements ? { entitlements: entry.entitlements } : {}), hardenedRuntime: entry.hardenedRuntime ?? true, options: entry.options ?? [] };
  });
}

const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export function signMacosEntries(entries, { identity, signOne, inspect, evidence = fileEvidence, hashFile = (file) => fileEvidence(file).sha256, identifiers, bundle }) {
  const planned = entries.map((entry) => {
    const relative = bundle ? path.relative(bundle, entry.file).split(path.sep).join("/") || "." : entry.file;
    const mapped = typeof identifiers === "function" ? identifiers(relative, entry) : identifiers ? Object.hasOwn(identifiers, relative) ? identifiers[relative] : undefined : undefined;
    const identifier = entry.identifier ?? mapped;
    if (identifier !== undefined) validateCodesignIdentifier(identifier, `identifier for ${relative}`);
    return identifier === undefined ? entry : { ...entry, identifier };
  });
  const records = [];
  for (const entry of planned) {
    const before = evidence(entry.file);
    const entitlementsSha256 = entry.entitlements ? hashFile(entry.entitlements) : null;
    const signed = signOne(macCodesignArgs({ ...entry, identity }));
    if (!signed || signed.error || signed.status !== 0) throw new Error(`codesign failed: ${signed?.stderr ?? signed?.error?.message ?? signed?.status}`);
    const verification = inspect("codesign", ["--verify", "--strict", "--all-architectures", ...(/\.app\/?$/.test(entry.file) ? ["--deep"] : []), "--verbose=4", entry.file]);
    const details = inspect("codesign", ["-dvv", entry.file]);
    if (!/valid on disk/i.test(verification) || !/satisfies its designated requirement/i.test(verification)) {
      throw new Error(`strict codesign verification failed for ${entry.file}`);
    }
    if (!new RegExp(`^Authority=${escapeRegExp(identity)}$`, "m").test(details) && !details.includes(`Authority=${identity}`)) {
      throw new Error(`codesign identity mismatch for ${entry.file}: expected ${identity}`);
    }
    const record = { file: entry.file, before, after: evidence(entry.file), codesign: "strict-valid", identity, timestampPresent: /(?:Timestamp|Signed Time)[=:]/i.test(details) };
    if (!record.timestampPresent) throw new Error(`Developer ID timestamp is missing for ${entry.file}`);
    record.codesignOptions = codesignOptionsValue(entry);
    if (entry.identifier !== undefined) {
      if (!details.includes(`Identifier=${entry.identifier}\n`)) throw new Error(`codesign identifier mismatch for ${entry.file}: expected ${entry.identifier}`);
      record.identifier = entry.identifier;
    }
    const policy = readBackMacPolicy(entry);
    if (policy) {
      if (policy.entitlementsSha256 !== entitlementsSha256) throw new Error(`entitlements file changed while signing ${entry.file}`);
      record.codePolicy = policy;
    }
    if (entry.entitlements) record.entitlements = { file: path.resolve(entry.entitlements), sha256: entitlementsSha256 };
    records.push(record);
  }
  return records;
}

export const readSignManifest = (file) => parseSignManifest(readFileSync(file, "utf8"));

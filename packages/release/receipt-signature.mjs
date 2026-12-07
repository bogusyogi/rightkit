import { createHash, createPublicKey, verify } from "node:crypto";

export const PROVENANCE_SCHEMA = "rustright.provenance.v1";
export const PROVENANCE_DOMAIN = "rustright-provenance-v1";

export class ProvenanceError extends Error {
  constructor(code, message) { super(message); this.name = "ProvenanceError"; this.code = code; }
}
const refuse = (code, message) => { throw new ProvenanceError(code, message); };

const sha256Hex = (data) => createHash("sha256").update(data).digest("hex");
const isRecord = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

function writeString(text, out) {
  let s = '"';
  for (const ch of text) {
    const code = ch.codePointAt(0);
    if (ch === '"') s += '\\"';
    else if (ch === "\\") s += "\\\\";
    else if (code < 0x20) s += `\\u${code.toString(16).padStart(4, "0")}`;
    else s += ch;
  }
  out.push(`${s}"`);
}

function writeCanonical(value, out) {
  if (value === null) out.push("null");
  else if (typeof value === "boolean") out.push(value ? "true" : "false");
  else if (typeof value === "number") {
    if (!Number.isSafeInteger(value)) refuse("canonical", "canonical JSON takes only safe integers");
    out.push(String(value));
  } else if (typeof value === "string") writeString(value, out);
  else if (Array.isArray(value)) {
    out.push("[");
    value.forEach((item, index) => { if (index > 0) out.push(","); writeCanonical(item, out); });
    out.push("]");
  } else if (isRecord(value)) {
    const keys = Object.keys(value).sort((a, b) => Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")));
    out.push("{");
    keys.forEach((key, index) => { if (index > 0) out.push(","); writeString(key, out); out.push(":"); writeCanonical(value[key], out); });
    out.push("}");
  } else refuse("canonical", `canonical JSON cannot carry a ${typeof value}`);
}

export function canonicalJson(value) {
  const out = [];
  writeCanonical(value, out);
  return out.join("");
}

export function signedBytes(payload) {
  return Buffer.from(`${PROVENANCE_DOMAIN}\n${canonicalJson(payload)}`, "utf8");
}

const HEX = /^(?:[0-9a-fA-F]{2})+$/;
const keyFromSec1 = (publicKeyHex) => {
  if (typeof publicKeyHex !== "string" || !HEX.test(publicKeyHex)) refuse("pin", "pinned public key is not hex");
  const bytes = Buffer.from(publicKeyHex, "hex");
  if (bytes.length !== 65 || bytes[0] !== 0x04) refuse("pin", "pinned public key is not an uncompressed SEC1 P-256 point");
  try {
    return createPublicKey({ key: { kty: "EC", crv: "P-256", x: bytes.subarray(1, 33).toString("base64url"), y: bytes.subarray(33, 65).toString("base64url") }, format: "jwk" });
  } catch { return refuse("pin", "pinned public key is not a P-256 point"); }
};

export function verifyProvenanceSignature(receipt, pins, jobId) {
  const envelope = receipt?.provenance;
  if (!isRecord(envelope)) refuse("legacy", "the receipt has no provenance envelope");
  if (envelope.schema !== PROVENANCE_SCHEMA) refuse("schema", "unknown provenance schema");
  const payload = envelope.payload;
  if (!isRecord(payload)) refuse("malformed", "payload is missing");
  const signature = envelope.signature;
  if (!isRecord(signature)) refuse("malformed", "signature is missing");
  if (signature.alg !== "ES256") refuse("alg", "signature algorithm must be ES256");
  if (!isRecord(pins) || typeof pins.publicKey !== "string" || !HEX.test(pins.publicKey)) refuse("pin", "pinned public key is not hex");
  if (sha256Hex(Buffer.from(pins.publicKey, "hex")) !== pins.keyId) refuse("pin", "pinned key id does not match the pinned public key");
  if (signature.keyId !== pins.keyId || payload.keyId !== pins.keyId) refuse("key", "the receipt was not signed by the pinned key");
  const key = keyFromSec1(pins.publicKey);
  if (typeof signature.value !== "string" || !/^[0-9a-fA-F]+$/.test(signature.value)) refuse("signature", "signature is not hex");
  if (signature.value.length !== 128) refuse("signature", "signature is not 64 bytes r||s");
  let good = false;
  try { good = verify("sha256", signedBytes(payload), { key, dsaEncoding: "ieee-p1363" }, Buffer.from(signature.value, "hex")); } catch (error) { if (error instanceof ProvenanceError) throw error; }
  if (!good) refuse("signature", "signature does not verify");
  if (payload.host !== pins.host) refuse("host", "signed for another host");
  if (payload.broker?.brokerDigest !== pins.brokerDigest) refuse("runtime", "signed by another broker runtime");
  if (typeof jobId !== "string" || payload.jobId !== jobId || receipt.id !== jobId) refuse("job", "the receipt is for another job");
  return payload;
}

export const PUBLICATION_CLAIM_SCHEMA = "rustright.publication-claim.v1";
export const PUBLICATION_CLAIM_DOMAIN = "rustright-publication-claim-v1";
export function claimSignedBytes(payload) {
  return Buffer.from(`${PUBLICATION_CLAIM_DOMAIN}\n${canonicalJson(payload)}`, "utf8");
}
const CLAIM_KEYS = ["broker", "command", "gate", "host", "jobId", "keyId", "nonce", "payloadSha256", "result", "schema"];
export function verifyPublicationClaim(doc, pins, jobId) {
  const claim = doc?.publication;
  if (!isRecord(claim)) refuse("legacy", "the job has no publication claim (its broker makes none)");
  if (claim.schema !== PUBLICATION_CLAIM_SCHEMA) refuse("schema", "unknown publication claim schema");
  const payload = claim.payload; const signature = claim.signature;
  if (!isRecord(payload)) refuse("malformed", "payload is missing");
  if (!isRecord(signature)) refuse("malformed", "signature is missing");
  if (payload.schema !== PUBLICATION_CLAIM_SCHEMA) refuse("schema", "the signed payload is not a publication claim");
  const extra = Object.keys(payload).filter((k) => !CLAIM_KEYS.includes(k));
  if (extra.length) refuse("malformed", `the claim carries fields it may not: ${extra.slice(0, 6).join(", ")}`);
  if (signature.alg !== "ES256") refuse("alg", "signature algorithm must be ES256");
  if (!isRecord(pins) || typeof pins.publicKey !== "string" || !HEX.test(pins.publicKey)) refuse("pin", "pinned public key is not hex");
  if (sha256Hex(Buffer.from(pins.publicKey, "hex")) !== pins.keyId) refuse("pin", "pinned key id does not match the pinned public key");
  if (signature.keyId !== pins.keyId || payload.keyId !== pins.keyId) refuse("key", "the claim was not signed by the pinned key");
  const key = keyFromSec1(pins.publicKey);
  if (typeof signature.value !== "string" || !/^[0-9a-fA-F]+$/.test(signature.value) || signature.value.length !== 128) refuse("signature", "signature is not 64 bytes r||s in hex");
  let good = false;
  try { good = verify("sha256", claimSignedBytes(payload), { key, dsaEncoding: "ieee-p1363" }, Buffer.from(signature.value, "hex")); } catch (error) { if (error instanceof ProvenanceError) throw error; }
  if (!good) refuse("signature", "signature does not verify");
  if (payload.host !== pins.host) refuse("host", "signed for another host");
  if (payload.broker?.brokerDigest !== pins.brokerDigest) refuse("runtime", "signed by another broker runtime");
  if (typeof jobId !== "string" || payload.jobId !== jobId || doc.id !== jobId) refuse("job", "the claim is for another job");
  return payload;
}

// R2.2 request identity: the caller retains these values before submission.
// Never derive expected identity from an untrusted receipt or publication bundle.
export function consolidatedRequestDigest({ repoKey, commit, workspace, to, nonce }) {
  if (!/^[0-9a-f]{16}$/.test(repoKey ?? "") || !/^[0-9a-f]{40}$/.test(commit ?? "") ||
      typeof workspace !== "string" || !workspace || !["check", "b", "build", "package"].includes(to) ||
      typeof nonce !== "string" || !nonce) refuse("request", "incomplete independently retained request identity");
  return sha256Hex(canonicalJson({ repoKey, commit, workspace, to, nonce }));
}

// A publication claim is intentionally path-free. Its payload hash must come
// from a previously verified full job, not from the claim being verified.
export function verifyConsolidatedPublicationClaim(doc, pins, expected) {
  consolidatedRequestDigest(expected);
  const payload = verifyPublicationClaim(doc, pins, expected.jobId);
  if (payload.nonce !== expected.nonce) refuse("nonce", "claim is for another request");
  if (payload.command !== expected.to) refuse("request", "claim is for another stage");
  if (!/^[0-9a-f]{40}$/.test(expected.tree ?? "") || payload.gate?.commit !== expected.commit || payload.gate?.tree !== expected.tree) refuse("evidence", "claim commit or tree differs");
  if (!/^[0-9a-f]{64}$/.test(expected.payloadSha256 ?? "") || payload.payloadSha256 !== expected.payloadSha256) refuse("evidence", "claim does not bind the independently verified provenance");
  if (payload.result?.status !== expected.status || payload.result?.exitCode !== expected.exitCode) refuse("evidence", "claim ending differs from the verified job");
  return payload;
}

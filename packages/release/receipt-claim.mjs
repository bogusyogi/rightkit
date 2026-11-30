import { createHash } from "node:crypto";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const SEALED_FOLDER = /[\\/]trusted-gates[\\/](?:candidates[\\/])?([0-9a-f]{64})[\\/]/i;

export const sealedOfGatePath = (gatePath) => SEALED_FOLDER.exec(String(gatePath ?? ""))?.[1]?.toLowerCase() ?? null;

export function claimOf(receiptDoc) {
  const id = receiptDoc?.provenance?.payload?.jobId; const publication = receiptDoc?.publication;
  if (typeof id !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(id) || !publication || typeof publication !== "object") return null;
  const bytes = Buffer.from(JSON.stringify({ id, publication }));
  return { id, bytes, sha256: sha256(bytes) };
}

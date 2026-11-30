// What a result record hands over of a broker job, and which sealed gate a run used. Read by the real-app acceptance (app-acceptance-run.mjs)
// and the host smoke (smoke-run.mjs). These two functions were part of the twelve-line result writer (acceptance-result.mjs), removed on 30 Nov 2026.
import { createHash } from "node:crypto";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const SEALED_FOLDER = /[\\/]trusted-gates[\\/](?:candidates[\\/])?([0-9a-f]{64})[\\/]/i;

/** The sealed gate a gate path is inside: the 64-hex folder an installed candidate or trusted gate is named after (its manifest's sha256), else null. */
export const sealedOfGatePath = (gatePath) => SEALED_FOLDER.exec(String(gatePath ?? ""))?.[1]?.toLowerCase() ?? null;

/** The claim a broker receipt hands over: { id, publication } with its bytes and sha256; null when the receipt has no publication claim or no job id. */
export function claimOf(receiptDoc) {
  const id = receiptDoc?.provenance?.payload?.jobId; const publication = receiptDoc?.publication;
  if (typeof id !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(id) || !publication || typeof publication !== "object") return null;
  const bytes = Buffer.from(JSON.stringify({ id, publication }));
  return { id, bytes, sha256: sha256(bytes) };
}

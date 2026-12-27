import { hex, unhex, verify } from "./protocol";

export const CHANGE_CONTEXT = "rightkit-relay-access-v1";
export const MAX_CHANGES = 256;
export const MAX_BODY_BYTES = 64 * 1024;
const CLOCK_SLACK_MS = 5 * 60 * 1000;

export interface Change {
  id: string;
  at: number;
  until: number | null;
  allowed: boolean;
}

export function owners(text: string): Set<string> {
  return new Set(text.split(/[\s,]+/).filter((id) => unhex(id, 32) !== null));
}

function readChange(value: unknown, now: number): Change | null {
  if (typeof value !== "object" || value === null) return null;
  const { id, at, until, allowed } = value as Record<string, unknown>;
  if (typeof id !== "string" || unhex(id, 32) === null) return null;
  if (typeof at !== "number" || !Number.isSafeInteger(at) || at <= 0 || at > now + CLOCK_SLACK_MS) return null;
  if (until !== null && (typeof until !== "number" || !Number.isSafeInteger(until))) return null;
  if (typeof allowed !== "boolean") return null;
  return { id, at, until, allowed };
}

export async function readSignedChanges(
  request: Request,
  allowedSigners: Set<string>,
  now: number,
): Promise<Change[] | Response> {
  const signer = request.headers.get("x-relay-key") ?? "";
  const key = unhex(signer, 32);
  const signature = unhex(request.headers.get("x-relay-signature") ?? "", 64);
  if (!key || !signature || !allowedSigners.has(signer)) return new Response("not an owner device", { status: 403 });
  if (Number(request.headers.get("content-length") ?? 0) > MAX_BODY_BYTES) {
    return new Response("too large", { status: 413 });
  }
  const body = new Uint8Array(await request.arrayBuffer());
  if (body.length > MAX_BODY_BYTES) return new Response("too large", { status: 413 });
  const audience = new URL(request.url).host;
  const digest = hex(new Uint8Array(await crypto.subtle.digest("SHA-256", body)));
  const message = new TextEncoder().encode(`${CHANGE_CONTEXT}\n${audience}\n${digest}`);
  if (!(await verify(key, signature, message))) return new Response("signature invalid", { status: 403 });
  let list: unknown;
  try {
    list = JSON.parse(new TextDecoder().decode(body));
  } catch {
    return new Response("not JSON", { status: 400 });
  }
  if (!Array.isArray(list) || list.length === 0 || list.length > MAX_CHANGES) {
    return new Response("expected 1 to 256 changes", { status: 400 });
  }
  const changes = list.map((one) => readChange(one, now));
  if (changes.some((one) => one === null)) return new Response("a change is malformed", { status: 400 });
  return changes as Change[];
}

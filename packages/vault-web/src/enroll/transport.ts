// Network side of enrollment. Used from the enrollment worker only. It talks to the sync server's origin, the only network
// origin a page's CSP is expected to allow, and carries opaque, already sealed or public bytes: pairing messages, the signed
// roster, the recovery proof and the recovery bundle. No key, password, Secret Key or recovery code is ever an argument
// here: the recovery code is turned into a lookup id and a signature by the core before this layer sees it.
//
// Route contract against RightKit `crates/rightkit-vault-sync-server` (`rightkit-sync-v2/1`).
// Calls fail closed with `relay` when the origin is not configured or the host is unreachable.
import { EnrollError } from "./errors.js";
import { ENROLL_LIMITS, PAIR_KINDS, isHexOf, isName, type Invitation, type PairKind, type RelayMessage } from "./types.js";

/** The bare https origin the app was built with, lower-cased, or undefined when it is missing or not an https origin. */
export function normalizeSyncOrigin(raw: string | undefined): string | undefined {
  const trimmed = raw?.trim();
  if (!trimmed || !/^https:\/\/[a-z0-9.-]+(:\d+)?$/i.test(trimmed)) return undefined;
  return trimmed.toLowerCase();
}

/**
 * The sync origin a build is given: empty when none is set (no network), and a throw with the app's `invalid` sentence when
 * one is set but refused, so a mistyped origin fails the build instead of shipping without sync.
 */
export function requireSyncOrigin(raw: string | undefined, invalid: string): string {
  const origin = normalizeSyncOrigin(raw);
  if (origin === undefined && (raw ?? "").trim() !== "") throw new Error(invalid);
  return origin ?? "";
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

/** Read a response body up to `max` bytes. Longer is refused without being parsed. */
async function boundedText(res: Response, max: number): Promise<string> {
  const declared = Number(res.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > max) throw new EnrollError("relay");
  const reader = res.body?.getReader();
  if (!reader) return "";
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) { void reader.cancel(); throw new EnrollError("relay"); }
    chunks.push(value);
  }
  const all = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) { all.set(c, at); at += c.byteLength; }
  return new TextDecoder("utf-8", { fatal: true }).decode(all);
}

export interface Call { readonly method: "GET" | "POST"; readonly path: string; readonly auth?: string; readonly body?: unknown; readonly signal?: AbortSignal }

/**
 * One request. No cookies, no redirects, no referrer, no cache, a hard timeout, JSON only, a size cap. The non-2xx body is
 * never shown: the caller gets `status` and nothing the server wrote.
 */
async function send(origin: string | undefined, call: Call): Promise<{ status: number; json: unknown }> {
  if (!origin) throw new EnrollError("relay");
  const signals = [AbortSignal.timeout(ENROLL_LIMITS.requestTimeoutMs), ...(call.signal ? [call.signal] : [])];
  let res: Response;
  try {
    res = await fetch(`${origin}${call.path}`, {
      method: call.method,
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      cache: "no-store",
      mode: "cors",
      headers: { accept: "application/json", ...(call.body !== undefined ? { "content-type": "application/json" } : {}), ...(call.auth ? { authorization: call.auth } : {}) },
      ...(call.body !== undefined ? { body: JSON.stringify(call.body) } : {}),
      signal: AbortSignal.any(signals),
    });
  } catch {
    throw new EnrollError("relay");
  }
  if (!/^application\/json\b/i.test(res.headers.get("content-type") ?? "") && res.status !== 204) {
    void res.body?.cancel();
    return { status: res.status, json: undefined };
  }
  if (res.status === 204) return { status: 204, json: undefined };
  try {
    return { status: res.status, json: JSON.parse(await boundedText(res, ENROLL_LIMITS.responseBytes)) as unknown };
  } catch {
    throw new EnrollError("relay");
  }
}

// ---------------------------------------------------------------------------------------------------------------
// Pairing mailbox (PROPOSED). A mailbox is one pairing session. The relay stores opaque bodies and cannot read, reorder
// past the limits, or add a message kind the client accepts. Auth is the invitation secret, which only keeps strangers
// out of the mailbox; it does not authenticate the approver. The short code does.
//   POST /v2/pair/{slot}/messages            { from, kind, body }     -> 201 { n }
//   GET  /v2/pair/{slot}/messages?after=n    -> { messages: [{ n, from, kind, body }], expiresAt }
// Server rules the client relies on: TTL 10 minutes from the first request, one `request` per slot, at most 8 messages,
// 512 KiB body, rate limit per IP and per account on slot creation and on `request`, mailbox deleted on completion.
// ---------------------------------------------------------------------------------------------------------------

const pairAuth = (inv: Invitation): string => `Pair ${inv.secret}`;

async function postPair(origin: string | undefined, inv: Invitation, kind: PairKind, body: string, signal?: AbortSignal): Promise<void> {
  if (body.length > ENROLL_LIMITS.relayBodyChars) throw new EnrollError("invalid");
  const { status } = await send(origin, { method: "POST", path: `/v2/pair/${inv.slot}/messages`, auth: pairAuth(inv), body: { from: "new", kind, body }, ...(signal ? { signal } : {}) });
  if (status === 410) throw new EnrollError("expired");
  if (status !== 201) throw new EnrollError("relay");
}

/** Messages from the approver after `after`. Anything not exactly the expected shape is refused, not skipped. */
async function fetchPair(origin: string | undefined, inv: Invitation, after: number, signal?: AbortSignal): Promise<{ messages: RelayMessage[]; expiresAt: number }> {
  const { status, json } = await send(origin, { method: "GET", path: `/v2/pair/${inv.slot}/messages?after=${Math.max(0, Math.floor(after))}`, auth: pairAuth(inv), ...(signal ? { signal } : {}) });
  if (status === 410 || status === 404) throw new EnrollError("expired");
  if (status !== 200 || !isRecord(json) || !Array.isArray(json["messages"]) || json["messages"].length > 8 || !Number.isSafeInteger(json["expiresAt"])) throw new EnrollError("relay");
  const messages: RelayMessage[] = [];
  for (const m of json["messages"] as unknown[]) {
    if (!isRecord(m) || !Number.isSafeInteger(m["n"]) || m["from"] !== "approver" || typeof m["kind"] !== "string" || !(PAIR_KINDS as readonly string[]).includes(m["kind"]) ||
        typeof m["body"] !== "string" || m["body"].length > ENROLL_LIMITS.relayBodyChars) throw new EnrollError("relay");
    messages.push({ n: m["n"] as number, from: "approver", kind: m["kind"] as PairKind, body: m["body"] });
  }
  return { messages, expiresAt: json["expiresAt"] as number };
}

// ---------------------------------------------------------------------------------------------------------------
// Recovery sign-in (PROPOSED). Server rules the client relies on: a challenge is returned for ANY lookup id so an unknown
// account or code is not distinguishable; challenges are one-use and expire in 2 minutes; `session` failures all answer
// 401 `recovery_failed`; attempts are rate-limited by account and by IP with a lockout that doubles; a recovery code is
// consumed by `enroll`, not by `session`; a recovery token reaches `bundle` and `enroll` and nothing else.
//   POST /v2/recovery/challenge   { account, lookup }                       -> { challenge, audience, expiresAt }
//   POST /v2/recovery/session     { account, lookup, challenge, signature } -> { token, expiresAt, scope: "recovery" }
//   POST /v2/recovery/webauthn/challenge  { account }                        -> { challenge, audience, expiresAt, credentialIds[] }
//   POST /v2/recovery/webauthn/session    { account, challenge, assertion }  -> { token, expiresAt, scope: "recovery" }
//   GET  /v2/recovery/bundle      (Bearer)  -> { meta, roster[], generation }       header and signed roster, ciphertext and public data
//   POST /v2/recovery/enroll      (Bearer)  { entry, statement, newVerifier }       one device, one use of the code
// ---------------------------------------------------------------------------------------------------------------

export interface Challenge { readonly challenge: string; readonly audience: string; readonly expiresAt: number }
export interface RecoverySession { readonly token: string; readonly expiresAt: number }

function asChallenge(origin: string | undefined, json: unknown): Challenge {
  if (!isRecord(json) || !isHexOf(json["challenge"], 32) || typeof json["audience"] !== "string" || !Number.isSafeInteger(json["expiresAt"])) throw new EnrollError("relay");
  // The audience is the origin the proof is for. A server that names another origin gets no signature.
  if (json["audience"] !== origin) throw new EnrollError("relay");
  return { challenge: json["challenge"], audience: json["audience"], expiresAt: json["expiresAt"] as number };
}

function asSession(status: number, json: unknown): RecoverySession {
  if (status === 401 || status === 403 || status === 429) throw new EnrollError("recovery_invalid");
  if (status !== 200 || !isRecord(json) || json["scope"] !== "recovery" || typeof json["token"] !== "string" || !/^[A-Za-z0-9._~+/=-]{16,2048}$/.test(json["token"]) || !Number.isSafeInteger(json["expiresAt"])) throw new EnrollError("relay");
  return { token: json["token"], expiresAt: json["expiresAt"] as number };
}

/** The exact text the recovery key signs (the core adds its own domain prefix). Binds account, challenge, audience and expiry. */
export const recoveryProofMessage = (account: string, lookup: string, c: Challenge): string =>
  ["rightpass-recovery/1", account, lookup, c.challenge, c.audience, String(c.expiresAt)].join("\n");

/** Every network call of enrollment, bound to one sync origin. */
export interface EnrollTransport {
  postPair(inv: Invitation, kind: PairKind, body: string, signal?: AbortSignal): Promise<void>;
  fetchPair(inv: Invitation, after: number, signal?: AbortSignal): Promise<{ messages: RelayMessage[]; expiresAt: number }>;
  recoveryChallenge(account: string, lookup: string): Promise<Challenge>;
  recoverySession(account: string, lookup: string, c: Challenge, signatureHex: string): Promise<RecoverySession>;
  recoveryBundle(token: string): Promise<string>;
  recoveryEnroll(token: string, entryJson: string, statementJson: string, newVerifier: string): Promise<void>;
}

/** The transport for one sync origin. With no origin every call refuses with `relay`. */
export function enrollTransport(origin: string | undefined): EnrollTransport {
  return {
    postPair: (inv, kind, body, signal) => postPair(origin, inv, kind, body, signal),
    fetchPair: (inv, after, signal) => fetchPair(origin, inv, after, signal),

    async recoveryChallenge(account, lookup) {
      if (!isName(account) || !isHexOf(lookup, 32)) throw new EnrollError("invalid");
      const { status, json } = await send(origin, { method: "POST", path: "/v2/recovery/challenge", body: { account, lookup } });
      if (status === 429) throw new EnrollError("recovery_invalid");
      if (status !== 200) throw new EnrollError("relay");
      return asChallenge(origin, json);
    },

    async recoverySession(account, lookup, c, signatureHex) {
      const { status, json } = await send(origin, { method: "POST", path: "/v2/recovery/session", body: { account, lookup, challenge: c.challenge, signature: signatureHex } });
      return asSession(status, json);
    },

    async recoveryBundle(token) {
      const { status, json } = await send(origin, { method: "GET", path: "/v2/recovery/bundle", auth: `Bearer ${token}` });
      if (status === 401 || status === 403) throw new EnrollError("recovery_invalid");
      if (status !== 200 || !isRecord(json) || !isRecord(json["meta"]) || !Array.isArray(json["roster"]) || json["roster"].length > ENROLL_LIMITS.rosterEntries || !Number.isSafeInteger(json["generation"])) throw new EnrollError("relay");
      // The raw text goes to the core, which verifies it. Re-serialising here is fine: the core accepts only its own shapes.
      return JSON.stringify(json);
    },

    async recoveryEnroll(token, entryJson, statementJson, newVerifier) {
      if (!isHexOf(newVerifier, 32)) throw new EnrollError("invalid");
      let entry: unknown;
      let statement: unknown;
      try { entry = JSON.parse(entryJson); statement = JSON.parse(statementJson); } catch { throw new EnrollError("internal"); }
      const { status } = await send(origin, { method: "POST", path: "/v2/recovery/enroll", auth: `Bearer ${token}`, body: { entry, statement, newVerifier } });
      if (status === 401 || status === 403) throw new EnrollError("recovery_invalid");
      if (status !== 200 && status !== 201) throw new EnrollError("relay");
    },
  };
}

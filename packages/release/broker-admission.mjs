import fs from "node:fs";
import net from "node:net";
import { spawnBrokerClient } from "./broker-client.mjs";
import path from "node:path";

const REQUEST_REF_SCHEMA = "rustright.request-ref.v1";
function readRequestRef(file) {
  let ref;
  try { ref = JSON.parse(fs.readFileSync(file, "utf8")); } catch (e) { throw new Error(`no request reference at ${file} (${e.message})`); }
  if (ref?.schema !== REQUEST_REF_SCHEMA || typeof ref.requestId !== "string" || !ref.requestId || typeof ref.workspace !== "string" || !path.isAbsolute(ref.workspace)) throw new Error(`${file} is not a ${REQUEST_REF_SCHEMA}`);
  return ref;
}

export const CARRIED_CANCEL_GRACE_MS = 15_000;
export const ADMISSION_POLL_MS = 5_000;
const FIRST_POLL_MS = 1_000;
export const STATUS_POLL_CONCURRENCY = 2;

export function createRunClock({ limitMs, onExpire, ceilingMs = null, onCeiling = () => {}, setTimer = setTimeout, clearTimer = clearTimeout, now = Date.now }) {
  let remaining = Math.max(0, Number(limitMs) || 0);
  let handle = null; let since = 0; let pausedAt = null; let ceilingHandle = null;
  let expired = false; let stopped = false; let queuedMs = 0; let ceilingHit = false;
  const clearCeiling = () => { if (ceilingHandle !== null) { clearTimer(ceilingHandle); ceilingHandle = null; } };
  const arm = () => {
    since = now();
    handle = setTimer(() => { handle = null; expired = true; clearCeiling(); onExpire(); }, remaining);
  };
  arm();
  if (ceilingMs !== null && Number.isFinite(ceilingMs) && ceilingMs > 0) {
    ceilingHandle = setTimer(() => {
      ceilingHandle = null;
      if (stopped || expired) return;
      ceilingHit = true; expired = true;
      if (handle !== null) { clearTimer(handle); handle = null; }
      if (pausedAt !== null) { queuedMs += now() - pausedAt; pausedAt = null; }
      onCeiling();
    }, ceilingMs);
    ceilingHandle?.unref?.();
  }
  return {
    pause() { if (stopped || expired || handle === null) return; clearTimer(handle); handle = null; remaining = Math.max(0, remaining - (now() - since)); pausedAt = now(); },
    resume() { if (stopped || expired || handle !== null) return; if (pausedAt !== null) { queuedMs += now() - pausedAt; pausedAt = null; } arm(); },
    stop() { if (handle !== null) { clearTimer(handle); handle = null; } clearCeiling(); if (pausedAt !== null) { queuedMs += now() - pausedAt; pausedAt = null; } stopped = true; },
    get expired() { return expired; },
    get ceilingHit() { return ceilingHit; },
    get queuedMs() { return queuedMs + (pausedAt !== null ? now() - pausedAt : 0); },
    get running() { return handle !== null; },
    get remainingMs() { return handle !== null ? Math.max(0, remaining - (now() - since)) : remaining; },
  };
}

export function brokerStateOf(stdout, requestId) {
  let doc;
  try { doc = JSON.parse(String(stdout)); } catch { return null; }
  const diagnosis = diagnoseControlReply(doc, requestId);
  return diagnosis.kind === "live" || diagnosis.kind === "terminal" ? diagnosis.state : null;
}

export function wireStatus({ endpoint, protocol, runtime, id, timeoutMs = 15_000, connect = (target) => net.connect({ path: target }) }) {
  return new Promise((resolve) => {
    let settled = false; let conn = null; let timer = null; let buffer = "";
    const finish = (frame) => { if (settled) return; settled = true; clearTimeout(timer); try { conn?.destroy(); } catch {  } resolve(frame); };
    if (typeof endpoint !== "string" || !endpoint || typeof id !== "string" || !id) { finish(null); return; }
    try { conn = connect(endpoint); } catch { finish(null); return; }
    // The deadline measures the broker, not this process: a timer that comes due while the event loop was held by
    // synchronous work (a long in-process scan) yields one poll turn first, so an answer already on the pipe is read.
    timer = setTimeout(() => setImmediate(() => finish(null)), timeoutMs); timer.unref?.();
    conn.on("connect", () => { try { conn.write(`${JSON.stringify({ type: "STATUS", protocol, runtime, id })}\n`); } catch { finish(null); } });
    conn.on("data", (chunk) => {
      buffer += String(chunk);
      if (buffer.length > (1 << 24)) { finish(null); return; }
      for (let at = buffer.indexOf("\n"); at >= 0; at = buffer.indexOf("\n")) {
        const line = buffer.slice(0, at); buffer = buffer.slice(at + 1);
        let frame = null; try { frame = JSON.parse(line); } catch { continue; }
        if (!frame || typeof frame !== "object") continue;
        if ((frame.type === "STATUS" && frame.id === id) || (frame.type === "RESULT" && frame.status === "REJECTED")) { finish(frame); return; }
      }
    });
    conn.on("error", () => finish(null));
    conn.on("close", () => finish(null));
  });
}

export function createBrokerLive({ client, env = process.env, spawn, platform = process.platform, wire = null, query = wireStatus }) {
  const call = async (args) => {
    try {
      const r = await spawnBrokerClient(spawn, client, args, { encoding: "utf8", env, timeout: 30_000, maxBuffer: 1 << 24, windowsHide: true }, { platform });
      return r && !r.error ? r : null;
    } catch { return null; }
  };
  return {
    async state(requestId) {
      if (wire) {
        const frame = await Promise.resolve().then(() => query({ ...wire, id: requestId })).catch(() => null);
        if (frame) { const d = diagnoseControlReply(frame, requestId); if (d.kind === "live" || d.kind === "terminal") return d.state; }
      }
      const r = await call(["status", requestId]); return r ? brokerStateOf(r.stdout, requestId) : null;
    },
    async cancel(requestId) { await call(["cancel", requestId]); },
  };
}

export function requestIdsOf(files) {
  const ids = [];
  for (const file of files) {
    try { if (fs.existsSync(file)) ids.push(readRequestRef(file).requestId); } catch {  }
  }
  return [...new Set(ids)];
}

export function createStatusPoller({ live, intervalMs = ADMISSION_POLL_MS, firstMs = Math.min(FIRST_POLL_MS, intervalMs), concurrency = STATUS_POLL_CONCURRENCY, setTimer = setTimeout, clearTimer = clearTimeout }) {
  const members = new Set();
  let timer = null; let tail = Promise.resolve(); let passes = 0;
  const width = Math.max(1, Math.trunc(Number(concurrency)) || 1);
  async function readAll(extra) {
    const snapshot = [...new Set([...members, ...extra])];
    const wanted = [...new Set(snapshot.flatMap((m) => m.ids()))];
    const states = new Map();
    const queue = [...wanted];
    await Promise.all(Array.from({ length: Math.min(width, queue.length) }, async () => {
      while (queue.length) {
        const id = queue.shift();
        states.set(id, await Promise.resolve().then(() => live.state(id)).catch(() => null));
      }
    }));
    for (const member of snapshot) if (members.has(member) || extra.includes(member)) member.apply(member.ids().map((id) => (states.has(id) ? states.get(id) : null)));
  }
  function pass(extra = []) {
    passes += 1;
    const run = tail.then(() => readAll(extra));
    tail = run.catch(() => {}).finally(() => { passes -= 1; });
    return run;
  }
  const schedule = (ms) => {
    timer = setTimer(() => { timer = null; pass().catch(() => {}).finally(() => { if (members.size > 0 && timer === null) schedule(intervalMs); }); }, ms);
    timer?.unref?.();
  };
  return {
    pass,
    idle: () => tail,
    register(member) {
      members.add(member);
      if (timer === null && passes === 0) schedule(firstMs);
      return () => { members.delete(member); if (members.size === 0 && timer !== null) { clearTimer(timer); timer = null; } };
    },
    get members() { return members.size; },
  };
}

export function watchBrokerAdmission({ clock, refFiles, live, poller = null, intervalMs = ADMISSION_POLL_MS, firstMs = Math.min(FIRST_POLL_MS, intervalMs), setTimer = setTimeout, clearTimer = clearTimeout }) {
  let stopped = false; let unregister = null; let last = [];
  const known = new Set();
  const own = poller ?? createStatusPoller({ live, intervalMs, firstMs, setTimer, clearTimer });
  const member = {
    ids() { const ids = requestIdsOf(refFiles()); for (const id of ids) known.add(id); return ids; },
    apply(states) {
      last = states;
      if (stopped) return;
      if (states.length === 0) { clock.resume(); return; }
      if (states.every((state) => state === "QUEUED")) clock.pause(); else clock.resume();
    },
  };
  return {
    async poll() { if (stopped) return null; await own.pass([member]); return last; },
    done: () => own.idle(),
    start() { if (!stopped && unregister === null) unregister = own.register(member); },
    stop() { stopped = true; if (unregister) { unregister(); unregister = null; } },
    known: () => [...known],
    async cancelKnown() {
      for (const id of requestIdsOf(refFiles())) known.add(id);
      await Promise.allSettled([...known].map((id) => live.cancel(id)));
    },
  };
}

const TERMINAL_STATES = new Set(["SUCCEEDED", "FAILED", "CANCELLED", "TIMED_OUT", "REJECTED"]);
const REFUSAL_CLASSES = Object.freeze({ RK_ADMISSION_PAUSED: "paused", RK_JOB_SUSPENDED: "suspended", RK_JOB_NOT_FOUND: "not-found", RK_ACTIVATION_PENDING: "activation-pending", RK_CUTOVER_DRAIN_PENDING: "cutover-drain" });
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

export const TYPED_REFUSALS = Object.freeze({
  RK_BROKER_BUSY: Object.freeze({ refusal: "broker-busy", retryable: true }),
  RK_RECOVERY_PENDING: Object.freeze({ refusal: "recovery-pending", retryable: true }),
  RK_STORAGE_BUDGET_UNAVAILABLE: Object.freeze({ refusal: "storage-budget-unavailable", retryable: true }),
  RK_ADAPTER_PIN_REQUIRED: Object.freeze({ refusal: "adapter-pin-required", retryable: false }),
  RK_OPERATION_DEADLINE: Object.freeze({ refusal: "operation-deadline", retryable: false }),
});

export function typedRefusalOf(...sources) {
  for (const source of sources) {
    if (!isObject(source)) continue;
    const named = typeof source.code === "string" && Object.hasOwn(TYPED_REFUSALS, source.code) ? source.code : null;
    const prefixed = named === null ? ["error", "message"].map((key) => (typeof source[key] === "string" ? /^\s*(?:error:\s*)?(RK_[A-Z0-9_]+)\b/.exec(source[key])?.[1] : null)).find((code) => code && Object.hasOwn(TYPED_REFUSALS, code)) ?? null : null;
    const code = named ?? prefixed;
    if (code !== null) return { code, ...TYPED_REFUSALS[code] };
  }
  return null;
}

export function diagnoseControlReply(event, expectedId = null) {
  const malformed = (message) => ({ kind: "malformed", message });
  if (!isObject(event) || typeof event.type !== "string") return malformed("the reply is not a typed object");
  const id = typeof event.id === "string" ? event.id : null;
  if (expectedId !== null && id !== null && expectedId !== id) return malformed("the reply names another request");
  const receiptOf = (state) => {
    const receipt = event.receipt;
    if (isObject(receipt)) {
      const receiptId = typeof receipt.id === "string" ? receipt.id : null;
      const want = expectedId ?? id;
      if (want !== null && receiptId !== null && want !== receiptId) return malformed("the receipt is for another request");
      if (want !== null && receiptId === null) return malformed("the receipt names no request");
      const typed = state === "FAILED" || state === "REJECTED" ? typedRefusalOf(receipt, { error: event.error }) : null;
      if (typed) return { kind: "refused", id, state, code: typed.code, refusal: typed.refusal, retryable: typed.retryable, message: typeof receipt.error === "string" ? receipt.error : typeof event.error === "string" ? event.error : "" };
      return { kind: "terminal", id, state, receipt };
    }
    if (receipt === undefined || receipt === null) return TERMINAL_STATES.has(state) ? malformed("a finished job's reply carries no receipt") : { kind: "live", id, state };
    return malformed("the receipt is not an object");
  };
  if (event.type === "STATUS") {
    if (typeof event.state !== "string" || event.state === "") return malformed("the status carries no state");
    if (event.state === "UNAVAILABLE") {
      const reason = (isObject(event.diagnostic) && typeof event.diagnostic.code === "string" ? event.diagnostic.code : null) ?? (typeof event.code === "string" ? event.code : null) ?? "unavailable";
      return { kind: "unavailable", id, reason };
    }
    return receiptOf(event.state);
  }
  if (event.type === "RESULT") {
    if (event.status === "REJECTED") {
      const code = typeof event.code === "string" ? event.code : null;
      const typed = typedRefusalOf(event);
      if (typed) return { kind: "refused", code: typed.code, refusal: typed.refusal, retryable: typed.retryable, message: typeof event.error === "string" ? event.error : "" };
      return { kind: "refused", code, refusal: (code !== null && Object.hasOwn(REFUSAL_CLASSES, code) ? REFUSAL_CLASSES[code] : "other"), retryable: false, message: typeof event.error === "string" ? event.error : "" };
    }
    return typeof event.status === "string" && TERMINAL_STATES.has(event.status) ? receiptOf(event.status) : malformed("the result carries no terminal status");
  }
  return malformed("the reply is not a STATUS or RESULT");
}


export const OPERATION_DEADLINE_ENV = "RUSTRIGHT_OPERATION_DEADLINE_MS";
export const CANCEL_WAIT_ENV = "RUSTRIGHT_CANCEL_WAIT_MS";
export const DEFAULT_CANCEL_WAIT_MS = 30_000;
export const STAGE_DEADLINE_AT_ENV = "RK_GATE_STAGE_DEADLINE_AT";

export function operationDeadlineEnv({ env = {}, deadlineMs = null, deadlineAt = null, now = Date.now() } = {}) {
  const set = Object.entries(env).find(([key]) => key.toUpperCase() === OPERATION_DEADLINE_ENV);
  if (set && String(set[1]).trim() !== "") return {};
  const at = deadlineAt ?? (Number.isFinite(Number(env[STAGE_DEADLINE_AT_ENV])) && Number(env[STAGE_DEADLINE_AT_ENV]) > 0 ? Number(env[STAGE_DEADLINE_AT_ENV]) : null);
  const budget = deadlineMs ?? (at !== null ? at - now : null);
  if (!Number.isFinite(budget) || budget === null) return {};
  return { [OPERATION_DEADLINE_ENV]: String(Math.max(1, Math.trunc(budget))) };
}

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { crateResults, readCargoStream } from "./crate-results.mjs";

const sha256 = (text) => crypto.createHash("sha256").update(text).digest("hex");

export function restrictCall(call, names) {
  const keep = new Set(names);
  const args = [];
  let had = false;
  for (let i = 0; i < call.args.length; i += 1) {
    if (call.args[i] === "--") { args.push(...call.args.slice(i)); break; }
    if (call.args[i] === "-p") { had = true; if (keep.has(call.args[i + 1])) args.push("-p", call.args[i + 1]); i += 1; continue; }
    args.push(call.args[i]);
  }
  return had ? { ...call, id: `${call.id}:green`, args, crates: call.crates.filter((c) => keep.has(c.name)) } : call;
}

export const CALL_KEY_ENV = Object.freeze(["ANDROID_NDK_HOME", "CI", "IPHONEOS_DEPLOYMENT_TARGET", "NDK_HOME", "RUSTDOCFLAGS", "RUST_BACKTRACE", "RUST_LOG", "SOURCE_DATE_EPOCH", "TZ"]);
export const CALL_DISPLAY_ENV = Object.freeze(["CARGO_TERM_COLOR", "NO_COLOR", "TERM", "__CF_USER_TEXT_ENCODING"]);

export function forwardedOf(job, { readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  try { const f = JSON.parse(readFile(job.receipt)).environment?.forwarded; return Array.isArray(f) && f.every((n) => typeof n === "string") ? f : null; } catch { return null; }
}
export function fullOutputOf(job, { readFile = (f) => fs.readFileSync(f, "utf8"), readBytes = (f) => fs.readFileSync(f) } = {}) {
  let receipt; try { receipt = JSON.parse(readFile(job.receipt)); } catch { return { dropped: null, full: null, why: "the receipt cannot be read" }; }
  const dropped = Number.isSafeInteger(receipt?.outputDroppedBytes) && receipt.outputDroppedBytes >= 0 ? receipt.outputDroppedBytes : null;
  if (!dropped) return { dropped, full: null, why: null };
  const no = (why) => ({ dropped, full: null, why });
  const so = receipt.output?.stdout;
  if (so !== undefined && so !== null) {
    const sl = so.log;
    if (!sl || typeof sl.path !== "string" || !sl.path) return no("the broker kept no log of the build's own output stream");
    if (sl.truncated !== false) return no("the log of the build's own output stream was cut at its size limit");
    if (!Number.isSafeInteger(sl.bytes) || sl.bytes !== so.bytes) return no("the log of the build's own output stream does not hold every byte of it");
    let sb; try { sb = readBytes(sl.path); } catch { return no("the log of the build's own output stream cannot be read (logs are removed after 7 days)"); }
    if (sb.length < sl.bytes) return no("the log of the build's own output stream is shorter on disk than the receipt says");
    return { dropped, full: Buffer.from(sb).subarray(0, sl.bytes).toString("utf8"), why: null };
  }
  const log = receipt.output?.log;
  if (typeof receipt.diagnosticsPath !== "string" || !receipt.diagnosticsPath || !log) return no("the receipt names no job log");
  if (log.truncated !== false) return no("the job log was itself cut at its size limit");
  if (!Number.isSafeInteger(log.bytes) || log.bytes !== receipt.output?.bytes) return no("the job log does not hold every byte the job wrote");
  let bytes; try { bytes = readBytes(receipt.diagnosticsPath); } catch { return no("the job log cannot be read (logs are removed after 7 days)"); }
  if (bytes.length < log.bytes) return no("the job log on disk is shorter than the receipt says");
  const full = Buffer.from(bytes).subarray(0, log.bytes).toString("utf8");
  for (const raw of full.split(/\r?\n/)) {
    if (!raw.includes('{"reason":')) continue;
    try { JSON.parse(raw.trim()); } catch { return no("the job log has other output written into one of Cargo's records (the log mixes both output streams)"); }
  }
  return { dropped, full, why: null };
}

export function signedBrokerOf(job, { readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  try { const d = JSON.parse(readFile(job.receipt)).provenance?.payload?.broker?.brokerDigest; return typeof d === "string" && d ? d : null; } catch { return null; }
}
export function unrememberable(forwarded) {
  if (!Array.isArray(forwarded)) return "its receipt does not say which environment variables the broker forwarded";
  const odd = forwarded.filter((n) => !CALL_KEY_ENV.includes(n) && !CALL_DISPLAY_ENV.includes(n));
  return odd.length ? `the broker forwarded ${odd.slice(0, 6).join(", ")}${odd.length > 6 ? `, +${odd.length - 6} more` : ""}, which the remembered-call key does not carry` : null;
}

export const CALL_KEY_SCHEMA = "rightkit.gate-call-key/3";

export function callKey(call, identity, env = {}, content) {
  for (const field of ["toolchain", "host", "broker"]) {
    if (typeof identity?.[field] !== "string" || !identity[field]) throw new TypeError(`callKey: identity.${field} is missing; a call cannot be remembered without it`);
  }
  if (typeof content !== "string" || !/^[0-9a-f]{64}$/.test(content)) throw new TypeError("callKey: content is missing; a call cannot be remembered without the digest of what it reads");
  return sha256(JSON.stringify({ v: 3, schema: CALL_KEY_SCHEMA, toolchain: identity.toolchain, host: identity.host, broker: identity.broker, content, cwd: call.cwd ?? ".", args: call.args, env: CALL_KEY_ENV.map((n) => [n, typeof env?.[n] === "string" ? env[n] : null]) }));
}

export function fileStore(dir) {
  const file = (key) => path.join(dir, `${key}.json`);
  return {
    get(key) { try { const v = JSON.parse(fs.readFileSync(file(key), "utf8")); return v?.schema === "rightkit.gate-call/1" && v.key === key ? v : null; } catch { return null; } },
    put(key, record) {
      fs.mkdirSync(dir, { recursive: true });
      const tmp = `${file(key)}.${process.pid}.tmp`;
      fs.writeFileSync(tmp, `${JSON.stringify({ schema: "rightkit.gate-call/1", key, ...record }, null, 1)}\n`);
      fs.renameSync(tmp, file(key));
    },
  };
}

const refusalOf = (sent) => (sent.refusal && sent.refusal.code !== "EXIT" ? sent.refusal : null);
const allPassed = (results) => results.length > 0 && results.every((r) => r.result === "passed");
const jobOf = (sent) => ({ exit: sent.status ?? null, requestId: sent.requestId ?? null, receipt: sent.receipt ?? null, receiptSha256: sent.receiptSha256 ?? null });

export function runCalls(options) {
  const { flows, outcomes, counts } = callFlows(options);
  const { send, onCall = () => {} } = options;
  flows.forEach((flow, i) => {
    let step = flow.next();
    while (!step.done) step = flow.next(send(step.value));
    outcomes[i] = step.value; onCall(step.value);
  });
  return { outcomes, counts };
}

export async function runCallsAsync(options) {
  const { flows, outcomes, counts } = callFlows(options);
  const { send, onCall = () => {}, waitsFor = () => [], calls } = options;
  const steps = flows.map((flow) => flow.next());
  const waits = calls.map((call, i) => (steps[i].done ? [] : waitsFor(call, i, calls).filter((j) => Number.isInteger(j) && j >= 0 && j < i)));
  const submit = (call) => { try { return Promise.resolve(send(call)); } catch (error) { return Promise.reject(error); } };
  const first = steps.map((step, i) => (step.done || waits[i].length ? null : submit(step.value)));
  const ended = [];
  const run = async (i) => {
    let step = steps[i]; let sent = first[i];
    if (!step.done && sent === null) { await Promise.allSettled(waits[i].map((j) => ended[j])); sent = submit(step.value); }
    while (!step.done) { const result = await sent; step = flows[i].next(result); sent = step.done ? null : submit(step.value); }
    outcomes[i] = step.value;
    await onCall(step.value);
  };
  for (let i = 0; i < flows.length; i += 1) ended[i] = run(i);
  const settled = await Promise.allSettled(ended);
  const failed = settled.find((s) => s.status === "rejected");
  if (failed) throw failed.reason;
  return { outcomes, counts };
}

function callFlows({ calls, store = null, identity, hostTriple, env = {}, forwarded = forwardedOf, output = fullOutputOf, signedBroker = signedBrokerOf, contentOf = null }) {
  const outcomes = [];
  const counts = { calls: calls.length, ran: 0, skipped: 0, jobs: 0, greenReruns: 0, notRemembered: 0 };
  const envOf = (which) => (typeof env === "function" ? env(which) : env);
  if (store && typeof contentOf !== "function") throw new TypeError("runCalls: a store needs contentOf(call), the digest of what the call reads; a pass cannot be remembered without it");
  const remember = (which, job, state) => {
    if (!store) return null;
    const ranBy = signedBroker(job, identity);
    if (ranBy !== identity.broker) { counts.notRemembered += 1; state.brokerChanged = true; return `its receipt says broker ${ranBy ?? "(not stated)"} ran it, the key names ${identity.broker}`; }
    const why = unrememberable(forwarded(job));
    if (why) { counts.notRemembered += 1; return why; }
    const content = contentOf(which);
    store.put(callKey(which, identity, envOf(which), content), { call: { id: which.id, cwd: which.cwd ?? ".", args: which.args }, content, job, crates: which.crates.map((c) => c.name) });
    return null;
  };
  const judge = (call, sent0) => {
    let sent = sent0; let hole = null;
    if (sent0.receipt) {
      const o = output(jobOf(sent0));
      if (o.dropped > 0 && typeof o.full === "string") sent = { ...sent0, stdout: o.full };
      else if (o.dropped > 0) hole = `the broker dropped ${o.dropped} bytes of this job's output and its log cannot stand in for it (${o.why}); this crate's result is not known`;
    }
    const judged = judgeWhole(call, sent);
    return hole ? judged.map((r) => (r.result === "failed" ? r : { crate: r.crate, result: "unknown", detail: hole })) : judged;
  };
  const judgeWhole = (call, sent) => {
    const refusal = refusalOf(sent) ? `${sent.refusal.code}: ${sent.refusal.message}` : null;
    if (call.consumer) {
      if (refusal) return call.crates.map((c) => ({ crate: c.name, result: "unknown", detail: refusal }));
      const s = readCargoStream({ stdout: sent.stdout ?? "", stderr: sent.stderr ?? "", targets: [hostTriple], host: hostTriple });
      const ok = s.finished && s.success === true && sent.status === 0;
      const why = ok ? "" : Object.entries(s.errors).slice(0, 4).map(([name, e]) => `${name}: ${e.rendered[0] ?? "error"}`).join(" | ") || (s.finished ? `the consumer call exited ${sent.status}` : "the consumer call produced no complete Cargo output");
      return call.crates.map((c) => ({ crate: c.name, result: ok ? "passed" : s.finished ? "failed" : "unknown", detail: why }));
    }
    return crateResults({ crates: call.crates, stdout: sent.stdout ?? "", stderr: sent.stderr ?? "", exit: sent.status ?? null, refusal, host: hostTriple });
  };
  const flow = function* (call) {
    const remembered = store ? store.get(callKey(call, identity, envOf(call), contentOf(call))) ?? null : null;
    let notRemembered = null; const state = { brokerChanged: false };
    if (remembered) {
      counts.skipped += 1;
      return { call, state: "skipped", results: call.crates.map((c) => ({ crate: c.name, result: "passed", detail: "" })), jobs: [], evidence: remembered.job };
    }
    counts.ran += 1; counts.jobs += 1;
    const first = yield call;
    let results = judge(call, first);
    const jobs = [jobOf(first)];
    let evidence = null;
    if (allPassed(results) && first.status === 0 && !refusalOf(first)) {
      evidence = jobs[0];
      notRemembered = remember(call, evidence, state);
    } else {
      const green = results.filter((r) => r.result === "passed").map((r) => r.crate);
      const reduced = green.length ? restrictCall(call, green) : null;
      if (reduced && reduced !== call && reduced.crates.length < call.crates.length) {
        counts.jobs += 1; counts.greenReruns += 1;
        const second = yield reduced;
        const again = judge(reduced, second);
        jobs.push(jobOf(second));
        const proven = allPassed(again) && second.status === 0 && !refusalOf(second);
        if (proven) {
          evidence = jobs[1];
          notRemembered = remember(reduced, evidence, state);
        } else {
          const byName = new Map(again.map((r) => [r.crate, r]));
          results = results.map((r) => (r.result !== "passed" ? r : byName.get(r.crate)?.result === "passed" ? { crate: r.crate, result: "unknown", detail: "passed in the together call, but the call naming only the passing crates did not exit 0" } : byName.get(r.crate) ?? r));
        }
      } else if (green.length) {
        results = results.map((r) => (r.result === "passed" ? { crate: r.crate, result: "unknown", detail: `the job exited ${first.status} with no failure attributed to a crate; nothing is proven` } : r));
      }
    }
    return { call, state: "ran", results, jobs, evidence, ...(notRemembered ? { notRemembered } : {}), ...(state.brokerChanged ? { brokerChanged: true } : {}) };
  };
  return { flows: calls.map((call) => flow(call)), outcomes, counts };
}

export function resultsByCrate(outcomes) {
  const out = {};
  const rank = { failed: 3, "not-built": 2, unknown: 1, passed: 0 };
  for (const o of outcomes) {
    for (const r of o.results) {
      const per = (out[r.crate] ??= {});
      const cur = (per[o.call.stage] ??= { result: "passed", detail: "", evidence: [], calls: [] });
      cur.calls.push({ id: o.call.id, result: r.result });
      if (rank[r.result] > rank[cur.result]) { cur.result = r.result; cur.detail = r.detail; }
      if (r.result === "passed" && o.evidence) cur.evidence.push({ call: o.call.id, ...o.evidence });
    }
  }
  return out;
}

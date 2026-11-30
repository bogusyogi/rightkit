import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { writeFileAtomic } from "./atomic-write.mjs";
import { acquireFileLock } from "./ios-lock.mjs";
import { explainKeyChange } from "./deterministic-scans.mjs";

const hash = (value) => createHash("sha256").update(value).digest("hex");
const digest = /^[0-9a-f]{64}$/;
const HISTORY_SCHEMA = 3;

// Separate from the mutable scan cache. Removing a scan result must leave its
// prior outcome available, including a cached failure or a previously seen key.
export function openClassAHistory(options) {
  return openHistory(options, "A");
}

export function openClassBHistory(options) {
  return openHistory(options, "B");
}

// A store this gate cannot use (one with no history, or with a history from before Class B was recorded) is set aside under a dated name
// beside it, and an empty store and history are started in the same fixed place. The gate does this itself and reports it once through
// `onRestart`; no caller chooses another folder (Adrian, 2026-11-24, rightkit#1514). The Cargo build output is elsewhere and is not touched.
const stamp = () => new Date().toISOString().replace(/[-:]/g, "").replace(/\.\d+Z$/, "Z");
function setAside(target) {
  let to = target + ".set-aside-" + stamp();
  for (let i = 1; fs.existsSync(to); i += 1) to = target + ".set-aside-" + stamp() + "-" + i;
  fs.renameSync(target, to);
  return to;
}

function openHistory({ historyRoot, storeDir, onRestart = null }, stage) {
  const label = "Class " + stage;
  const store = path.resolve(storeDir);
  const relative = path.relative(store, path.resolve(historyRoot));
  if (relative === "" || (!path.isAbsolute(relative) && relative !== ".." && !relative.startsWith(".." + path.sep))) throw new Error(label + " cache history must be outside " + store);
  const namespace = hash(process.platform === "win32" ? store.toLowerCase() : store);
  const file = path.join(historyRoot, namespace + ".json");
  const save = (document) => {
    const body = JSON.stringify(document);
    writeFileAtomic(file, JSON.stringify({ sha256: hash(body), body }), { mode: 0o600 });
  };
  const read = () => {
    const envelope = JSON.parse(fs.readFileSync(file, "utf8"));
    if (typeof envelope.body !== "string" || hash(envelope.body) !== envelope.sha256) throw new Error("invalid " + label + " cache history checksum: " + file);
    const body = JSON.parse(envelope.body);
    if (body.namespace !== namespace || ![1, 2, HISTORY_SCHEMA].includes(body.schema)) throw new Error("invalid " + label + " cache history: " + file);
    if (body.schema === 1 && !Array.isArray(body.rows)) throw new Error("invalid Class A cache history: " + file);
    if ((body.schema === 2 || body.schema === HISTORY_SCHEMA) && (!body.stages || !Array.isArray(body.stages.A) || !Array.isArray(body.stages.B))) throw new Error("invalid " + label + " cache history: " + file);
    return body;
  };
  const rowsFor = (document) => {
    if (stage === "B" && document.schema === 1) throw new Error("Class B cache history missing at " + file + " for legacy store " + store + ". Restore verified independent Class B history or select a new store for a declared cold run.");
    return new Map(document.schema === 1 ? document.rows : document.stages[stage]);
  };
  const restart = (reason) => {
    // The old store goes first: if it cannot be moved (a file in it is held open), nothing has changed and the run stops with the reason.
    let storeAside = null; let historyAside = null;
    try {
      if (fs.existsSync(store)) storeAside = setAside(store);
      if (fs.existsSync(file)) historyAside = setAside(file);
      fs.mkdirSync(store, { recursive: true });
    } catch (cause) {
      throw new Error(label + " cache at " + store + " cannot be used (" + reason + ") and could not be set aside: " + (cause.code ?? cause.message));
    }
    save({ schema: HISTORY_SCHEMA, namespace, stages: { A: [], B: [] } });
    if (typeof onRestart === "function") onRestart({ store, reason, storeAside, historyAside });
    return new Map();
  };
  let baseline;
  try {
    const document = read();
    if ((stage === "B" && document.schema === 1) || document.schema === 2) {
      const why = document.schema === 1
        ? "its history was written before compile results were recorded"
        : "its history used legacy gate-bound keys (checker#/RUSTRIGHT_*); resetting once to cross-gate schema 3";
      const lock = acquireFileLock(file + ".lock", label + " cache history");
      try {
        const again = read();
        baseline = (stage === "B" && again.schema === 1) || again.schema === 2 ? restart(why) : rowsFor(again);
      } finally { lock.release(); }
    } else baseline = rowsFor(document);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    const lock = acquireFileLock(file + ".lock", label + " cache history");
    try {
      if (fs.existsSync(file)) baseline = rowsFor(read());
      else {
        fs.mkdirSync(path.dirname(store), { recursive: true });
        // Exclusive creation establishes a first-use store. An already existing
        // cache without independent evidence must never silently forecast all misses.
        let existing = false;
        try { fs.mkdirSync(store); } catch (cause) {
          if (cause.code !== "EEXIST") throw cause;
          existing = true;
        }
        if (existing) baseline = restart("it has no history");
        else {
          baseline = new Map();
          // Both classes acquire their independent first-use evidence in one
          // atomic write, before either class may populate the physical store.
          save({ schema: HISTORY_SCHEMA, namespace, stages: { A: [], B: [] } });
        }
      }
    } finally { lock.release(); }
  }

  function forecast(fingerprints) {
    return fingerprints.map(({ id, key, failureKey, command, inputs, toolVersion, environment, invocationId, retainedSourceEligible, featureContext, problem, uncacheableReason }) => {
      const prior = baseline.get(id);
      if (problem) throw new Error(id + ": " + problem);
      if (!key && uncacheableReason) return { id, expected: "uncacheable", reason: uncacheableReason };
      if (!digest.test(key)) throw new Error(id + ": invalid result key");
      // This is evidence of the original invocation, never a pass stored under
      // the member's solo key. Only an identical complete member identity may
      // retain that invocation's result after another member changes.
      const knownSource = stage === "B" && invocationId === id ? prior?.sources?.find((entry) => entry.memberKey === key) : null;
      const source = knownSource && retainedSourceEligible !== false && featureContext && JSON.stringify(knownSource.featureContext) === JSON.stringify(featureContext) ? knownSource : null;
      const pass = prior?.passes.includes(key);
      const fail = failureKey && prior?.failures.includes(failureKey);
      if (pass && fail) throw new Error(id + ": conflicting prior pass & failure evidence");
      if (pass) return { id, key, expected: "hit", status: "pass", reason: "prior verified result for this key" };
      if (source) {
        if (fail) throw new Error(id + ": conflicting prior invocation pass & member failure evidence");
        return { id, key: source.key, expected: "hit", status: "pass", source, reason: "unchanged member of prior verified feature-equivalent invocation" };
      }
      if (pass || fail) return { id, key: pass ? key : failureKey, expected: "hit", status: pass ? "pass" : "fail", reason: "prior verified result for this key" };
      if (!prior) return { id, key, expected: "run", reason: "first observation of row in this store" };
      const changes = explainKeyChange(prior.last, { inputs, toolVersion, inherited: environment, ...(command !== undefined ? { command } : {}) });
      if (knownSource && !source) changes.invocationContext = { reason: retainedSourceEligible === false ? "consumer requires its own invocation evidence" : "feature-resolution context changed", from: knownSource.featureContext ?? null, to: featureContext ?? null };
      if (stage === "B" && prior.last.invocationId !== invocationId) changes.invocation = { from: prior.last.invocationId ?? null, to: invocationId ?? null };
      if (!changes.inputsChanged && !changes.tool && !changes.inheritedEnv && !changes.invocation && !changes.invocationContext && !changes.command) throw new Error(id + ": result key changed without an identified change to its inputs, tool, environment or invocation. Cause unknown. Previous key " + prior.last.key + ", current key " + key);
      const commandChanged = Boolean(changes.command) || (prior.last.command !== undefined && command !== undefined && prior.last.command !== command);
      if (changes.inputs.length > 0 || commandChanged || changes.invocation || changes.invocationContext) {
        return { id, key, priorKey: prior.last.key, expected: "run", changes, reason: "no prior result for this input, tool & environment identity" };
      }
      // D15 / Nov 19 rule: source inputs & command stayed identical, so only non-input key parts (inheritedEnv, toolVersion, environment) drifted.
      // Predict "hit" so classACacheMismatch sees expected "hit" vs actual "run" and stops before dispatch with RK_CACHE_DIVERGENCE.
      return { id, key, priorKey: prior.last.key, expected: "hit", unexpectedDrift: changes, reason: "source inputs unchanged; unexpected non-input key drift" };
    });
  }

  function record({ fingerprints, retained, mismatches }) {
    if (mismatches.length) throw new Error("refused " + label + " stage cannot advance cache history");
    const current = new Map(fingerprints.map((row) => [row.id, row]));
    for (const { id, key, status, source } of retained) {
      const row = current.get(id);
      if (!row || !["pass", "fail"].includes(status) || !digest.test(key) || key !== (status === "pass" ? row.key : row.failureKey)) throw new Error(id + ": stored evidence does not match frozen identity");
      if (source && (stage !== "B" || status !== "pass" || source.schema !== "rightkit.retained-invocation/2" || source.key !== key || source.memberKey !== row.memberFingerprint?.key || !digest.test(source.rowDigest) || source.scan?.id !== row.invocationId || !source.scan?.batch?.members?.includes(id))) throw new Error(id + ": invocation source does not match frozen member identity");
    }
    const changes = retained.filter(({ id, key, status, source }) => {
      const previous = baseline.get(id);
      return previous?.last.key !== key || !(status === "pass" ? previous.passes : previous.failures).includes(key) || (source && !previous?.sources?.some((entry) => entry.memberKey === source.memberKey && entry.key === key));
    });
    if (!changes.length) return;
    const lock = acquireFileLock(file + ".lock", label + " cache history");
    try {
      const document = read();
      const merged = rowsFor(document);
      for (const { id, key, status, source } of changes) {
        const row = current.get(id);
        const entry = merged.get(id) ?? { passes: [], failures: [] };
        const keys = status === "pass" ? entry.passes : entry.failures;
        if (!keys.includes(key)) keys.push(key);
        // A subsequent standalone observation owns this identity. In particular
        // a failure must never leave an older group pass eligible for reuse.
        if (!source && row.memberFingerprint?.key) entry.sources = (entry.sources ?? []).filter((item) => item.memberKey !== row.memberFingerprint.key);
        if (source) {
          entry.sources ??= [];
          entry.sources = entry.sources.filter((item) => item.memberKey !== source.memberKey);
          entry.sources.push(source);
        }
        entry.last = { key, inputs: row.inputs, toolVersion: row.toolVersion, inherited: row.environment, ...(row.command !== undefined ? { command: row.command } : {}), ...(stage === "B" ? { invocationId: row.invocationId } : {}) };
        merged.set(id, entry);
      }
      if (document.schema === 1) document.rows = [...merged];
      else document.stages[stage] = [...merged];
      save(document);
    } finally { lock.release(); }
  }
  return { file, forecast, record };
}

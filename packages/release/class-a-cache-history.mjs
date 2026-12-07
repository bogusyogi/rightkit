import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { writeFileAtomic } from "./atomic-write.mjs";
import { acquireFileLock } from "./ios-lock.mjs";
import { explainKeyChange } from "./deterministic-scans.mjs";

const hash = (value) => createHash("sha256").update(value).digest("hex");
const digest = /^[0-9a-f]{64}$/;
// The gate code that builds row keys. A row's history names the scheme that recorded it: a key that drifted with
// unchanged inputs under the same scheme is a divergence (the gate cannot explain its own key), while one recorded by
// another gate build is a key-scheme change, which reads as a miss for that row (AA19), not a refusal.
const KEY_SCHEME_FILES = ["./deterministic-scans.mjs", "./step1c.mjs", "./class-a-cache-history.mjs", "./bin/rightkit-gate.mjs", "./gate/legacy-main.mjs"];
export const KEY_SCHEME = (() => {
  const h = createHash("sha256");
  for (const file of KEY_SCHEME_FILES) {
    try { h.update(file).update("\0").update(fs.readFileSync(new URL(file, import.meta.url))); } catch { h.update(file).update("\0absent"); }
  }
  return h.digest("hex").slice(0, 16);
})();
// Schema 4: compile rows are keyed on cargo version + broker protocol, no broker digest (NN-14), and live in a sibling result store
// (`rightkit-gate-cache-v4`) with its own `.schema4.json` history file. 0.6.94 keeps `rightkit-gate-cache` + `.json` untouched, and this gate
// reads what the store before it proved: Class A keys did not change, so their history and result files are carried over and those rows
// hit (NN23). Compile-row keys did change, so Class B starts with no history, and a stage with no history whose earlier store had some
// stops before dispatch until Adrian has approved that cold run for the commit (SSOT D15: "if cash misses, it should stop, and I need to know why").
// The approval is one file per commit that only Adrian creates, `<approvals>/<40-hex commit>.txt` (`coldRunApprovalFile`), the same file the run
// guard reads.
const HISTORY_SCHEMA = 4;
const SCHEMA_FILE = ".schema4.json";
const EARLIER_SCHEMA_FILES = [".schema3.json", ".json"];
const STORE_SUFFIX = "-v4";
// Where Adrian's per-commit approvals live on the two build hosts (workspace rule: run output under D:\scratch or /Volumes/D/scratch).
const COLD_APPROVALS = { win32: "D:\\scratch\\gate-ready\\approvals", darwin: "/Volumes/D/scratch/gate-ready/approvals" };
export function coldRunApprovalFile(commit, { platform = process.platform } = {}) {
  const dir = COLD_APPROVALS[platform];
  if (!dir || !/^[0-9a-f]{40}$/.test(String(commit ?? ""))) return null;
  return dir + (platform === "win32" ? "\\" : "/") + commit + ".txt";
}

export function openClassAHistory(options) {
  return openHistory(options, "A");
}

export function openClassBHistory(options) {
  return openHistory(options, "B");
}

const stamp = () => new Date().toISOString().replace(/[-:]/g, "").replace(/\.\d+Z$/, "Z");
function setAside(target) {
  let to = target + ".set-aside-" + stamp();
  for (let i = 1; fs.existsSync(to); i += 1) to = target + ".set-aside-" + stamp() + "-" + i;
  fs.renameSync(target, to);
  return to;
}

function openHistory({ historyRoot, storeDir, onRestart = null, keyScheme = KEY_SCHEME }, stage) {
  const label = "Class " + stage;
  const store = path.resolve(storeDir);
  const relative = path.relative(store, path.resolve(historyRoot));
  if (relative === "" || (!path.isAbsolute(relative) && relative !== ".." && !relative.startsWith(".." + path.sep))) throw new Error(label + " cache history must be outside " + store);
  const namespace = hash(process.platform === "win32" ? store.toLowerCase() : store);
  const file = path.join(historyRoot, namespace + SCHEMA_FILE);
  const earlierHistory = () => EARLIER_SCHEMA_FILES.some((suffix) => fs.existsSync(path.join(historyRoot, namespace + suffix)));
  // The store this one replaced: the sibling folder without the schema suffix, with its own history file.
  const earlierStore = path.basename(store).endsWith(STORE_SUFFIX) ? store.slice(0, -STORE_SUFFIX.length) : null;
  const earlierDocument = () => {
    if (!earlierStore) return null;
    const earlierNamespace = hash(process.platform === "win32" ? earlierStore.toLowerCase() : earlierStore);
    for (const suffix of EARLIER_SCHEMA_FILES) {
      let envelope;
      try { envelope = JSON.parse(fs.readFileSync(path.join(historyRoot, earlierNamespace + suffix), "utf8")); }
      catch (error) { if (error.code === "ENOENT") continue; throw error; }
      if (typeof envelope.body !== "string" || hash(envelope.body) !== envelope.sha256) throw new Error("invalid earlier " + label + " cache history checksum for " + earlierStore);
      const body = JSON.parse(envelope.body);
      if (body.namespace !== earlierNamespace) throw new Error("invalid earlier " + label + " cache history for " + earlierStore);
      if (body.schema === 3 && body.stages && Array.isArray(body.stages.A) && Array.isArray(body.stages.B)) return body;
    }
    return null;
  };
  // First open of a new store: carry over the Class A rows and the result files they name. A result file is content-addressed by its key,
  // so a copy proves exactly what the original did; a row whose key is absent from the earlier store is carried without that key.
  const firstDocument = () => {
    const earlier = earlierDocument();
    const rows = [];
    for (const [id, entry] of earlier?.stages.A ?? []) {
      const kept = (keys) => (keys ?? []).filter((key) => {
        if (!digest.test(key)) return false;
        const to = path.join(store, key + ".json");
        if (fs.existsSync(to)) return true;
        try { fs.copyFileSync(path.join(earlierStore, key + ".json"), to); return true; } catch (error) { if (error.code === "ENOENT") return false; throw error; }
      });
      const passes = kept(entry.passes); const failures = kept(entry.failures);
      if (entry.last && (passes.length || failures.length)) rows.push([id, { passes, failures, last: entry.last }]);
    }
    return { schema: HISTORY_SCHEMA, namespace, stages: { A: rows, B: [] }, ...(earlier ? { carriedFrom: { store: earlierStore, classA: rows.length, classBLeftCold: earlier.stages.B.length } } : {}) };
  };
  const save = (document) => {
    const body = JSON.stringify(document);
    writeFileAtomic(file, JSON.stringify({ sha256: hash(body), body }), { mode: 0o600 });
  };
  const read = () => {
    const envelope = JSON.parse(fs.readFileSync(file, "utf8"));
    if (typeof envelope.body !== "string" || hash(envelope.body) !== envelope.sha256) throw new Error("invalid " + label + " cache history checksum: " + file);
    const body = JSON.parse(envelope.body);
    if (body.namespace !== namespace || ![1, 2, 3, HISTORY_SCHEMA].includes(body.schema)) throw new Error("invalid " + label + " cache history: " + file);
    if (body.schema === 1 && !Array.isArray(body.rows)) throw new Error("invalid Class A cache history: " + file);
    if ((body.schema >= 2) && (!body.stages || !Array.isArray(body.stages.A) || !Array.isArray(body.stages.B))) throw new Error("invalid " + label + " cache history: " + file);
    return body;
  };
  const rowsFor = (document) => {
    if (stage === "B" && document.schema === 1) throw new Error("Class B cache history missing at " + file + " for legacy store " + store + ". Restore verified independent Class B history or select a new store for a declared cold run.");
    return new Map(document.schema === 1 ? document.rows : document.stages[stage]);
  };
  const restart = (reason) => {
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
        : "its history used legacy gate-bound keys (checker#/RUSTRIGHT_*); resetting once to cross-gate schema 4";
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
        let existing = false;
        try { fs.mkdirSync(store); } catch (cause) {
          if (cause.code !== "EEXIST") throw cause;
          existing = true;
        }
        if (existing && earlierHistory()) {
          const first = firstDocument();
          save(first);
          baseline = rowsFor(first);
        } else if (existing) baseline = restart("it has no history");
        else {
          const first = firstDocument();
          save(first);
          baseline = rowsFor(first);
        }
      }
    } finally { lock.release(); }
  }
  // A history file this store got before the carry-over existed, still without a row: carry over now, once (`carriedFrom` marks it).
  if (baseline.size === 0 && earlierStore) {
    const lock = acquireFileLock(file + ".lock", label + " cache history");
    try {
      const again = read();
      if (again.schema === HISTORY_SCHEMA && !again.carriedFrom && again.stages.A.length === 0 && again.stages.B.length === 0) {
        fs.mkdirSync(store, { recursive: true });
        const first = firstDocument();
        if (first.carriedFrom) { save(first); baseline = rowsFor(first); }
      } else baseline = rowsFor(again);
    } finally { lock.release(); }
  }

  // A stage with no history at all, in a store that replaced one which had rows for it, would run every row cold. That is a miss the
  // inputs do not explain: it stops here, before lookup and dispatch, unless Adrian's approval file for this store is present.
  function coldStoreProblem(fingerprints, { commit = null, platform = process.platform } = {}) {
    if (baseline.size > 0 || fingerprints.length === 0) return null;
    let carried;
    try { carried = read().carriedFrom ?? null; } catch { carried = null; }
    const earlierRows = stage === "A" ? (earlierDocument()?.stages.A.length ?? 0) : (carried?.classBLeftCold ?? earlierDocument()?.stages.B.length ?? 0);
    const approval = coldRunApprovalFile(commit, { platform });
    if (!earlierRows || (approval && fs.existsSync(approval))) return null;
    return label + " cache store " + store + " has no history, and the store it replaced (" + earlierStore + ") had " + earlierRows + " row(s): all " + fingerprints.length + " row(s) of this run would run cold because the gate's key for them changed, not their inputs. Nothing was dispatched. Adrian allows a cold run of a commit by creating " + (approval ?? "<approvals>/<40-hex commit>.txt (this forecast was given no commit on a build host)") + " himself";
  }

  function forecast(fingerprints, context = {}) {
    const cold = coldStoreProblem(fingerprints, context);
    if (cold) throw new Error(cold);
    return fingerprints.map(({ id, key, failureKey, command, inputs, toolVersion, environment, invocationId, retainedSourceEligible, featureContext, problem, uncacheableReason }) => {
      const prior = baseline.get(id);
      if (problem) throw new Error(id + ": " + problem);
      if (!key && uncacheableReason) return { id, expected: "uncacheable", reason: uncacheableReason };
      if (!digest.test(key)) throw new Error(id + ": invalid result key");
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
      if (prior.last.scheme !== keyScheme) {
        return { id, key, priorKey: prior.last.key, expected: "run", changes, reason: `key scheme changed: recorded by gate key scheme ${prior.last.scheme ?? "(before key schemes were recorded)"}, this gate is ${keyScheme}` };
      }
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
        if (!source && row.memberFingerprint?.key) entry.sources = (entry.sources ?? []).filter((item) => item.memberKey !== row.memberFingerprint.key);
        if (source) {
          entry.sources ??= [];
          entry.sources = entry.sources.filter((item) => item.memberKey !== source.memberKey);
          entry.sources.push(source);
        }
        entry.last = { key, scheme: keyScheme, inputs: row.inputs, toolVersion: row.toolVersion, inherited: row.environment, ...(row.command !== undefined ? { command: row.command } : {}), ...(stage === "B" ? { invocationId: row.invocationId } : {}) };
        merged.set(id, entry);
      }
      if (document.schema === 1) document.rows = [...merged];
      else document.stages[stage] = [...merged];
      save(document);
    } finally { lock.release(); }
  }
  return { file, forecast, record };
}

import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { writeFileAtomic } from "./atomic-write.mjs";
import { platformDirOf } from "./platform-dir.mjs";

export const STAGES = Object.freeze(["check", "compile", "package"]);
export const RECEIPT_SCHEMA = "rightkit.gate-receipt/1";
export const RUN_ENV = "RK_GATE_RUN";
export const CHECKOUT_ENV = "RK_GATE_CHECKOUT";

const sha256 = (data) => createHash("sha256").update(data).digest("hex");

export const STAGE_SOURCES = Object.freeze({
  check: { compiles: false, packages: false, source: "snapshot" },
  compile: { compiles: true, packages: false, source: "snapshot" },
  package: { compiles: true, packages: true, source: "snapshot", implemented: true, witnessed: false, pending: "route implemented in code (rows 7.04 and 7.04c: release-artifact-path.mjs binds each Cargo manifest's target, one resolver reads every declared artifact path); awaiting 7.04c green on L, M and D: the dev-broker rows need the snapshot carrier (rows 7.20 to 7.24) and RustRight's item-4 dev pins" },
  qualify: { compiles: false, packages: false, source: "snapshot", implemented: true, witnessed: false, pending: "qa --stage installed takes its identity from the split (release-qa-command.mjs, row 7.04); awaiting its tests on every host" },
  release: { compiles: false, packages: false, source: "publisher", basis: "release is not a door stage (the door takes --to check, compile or ci); publication runs through right-release, in the trusted publisher on hosted CI with its normal checkout (docs/GATE-CONTRACT.md), and only uploads sealed bytes" },
  stage: { compiles: false, packages: false, source: "sealed", basis: "stage packs the sealed directory and its receipt into the publisher's draft release; it compiles nothing" },
  "unit:check": { compiles: false, packages: false, source: "snapshot" },
  "unit:compile": { compiles: true, packages: false, source: "snapshot" },
  "unit:package": { compiles: true, packages: true, source: "snapshot" },
  "unit:qualify": { compiles: false, packages: false, source: "snapshot" },
  "unit:tool": { compiles: true, packages: false, source: "snapshot" },
  "unit:release": { compiles: false, packages: false, source: "publisher", basis: "a unit release is dispatched to the trusted publisher (releaseUnit); it compiles nothing here" },
});

export function stageReadiness(stage, table = STAGE_SOURCES) {
  const row = table[stage];
  if (!row) return null;
  const implemented = row.source === "snapshot" ? row.implemented !== false : true;
  const pending = typeof row.pending === "string" && row.pending ? row.pending : null;
  return { stage, implemented, witnessed: pending === null && row.witnessed !== false, pending, appFacingReady: implemented && pending === null && row.witnessed !== false };
}

export function stageSourceProblems(table = STAGE_SOURCES) {
  const out = [];
  for (const [stage, row] of Object.entries(table)) {
    if (!row.compiles && !row.packages) continue;
    if (row.source === "snapshot") continue;
    if (typeof row.basis === "string" && row.basis && ["sealed", "publisher"].includes(row.source)) continue;
    if (row.source === "checkout" && typeof row.gap === "string" && row.gap) continue;
    out.push({ stage, problem: `${stage} compiles or packages and its source is ${JSON.stringify(row.source)} with no snapshot source, exclusion basis or registered gap` });
  }
  return out;
}

export function stageSourceGaps(table = STAGE_SOURCES) {
  return Object.entries(table).filter(([, row]) => row.source === "checkout" && (row.compiles || row.packages)).map(([stage]) => stage);
}

export function stagesTo(target) {
  const i = STAGES.indexOf(target);
  return i < 0 ? null : STAGES.slice(0, i + 1);
}

export const UNIT_STAGES = Object.freeze([...STAGES, "qualify", "release"]);

export function unitStagesTo(target) {
  const i = UNIT_STAGES.indexOf(target);
  return i < 0 ? null : UNIT_STAGES.slice(0, i + 1);
}

export function gateStateDir(commonDir) {
  return path.join(commonDir, "rightkit-gate");
}

export function startRun({ commonDir, commit, tree, stage, source, pid = process.pid, write = fs.writeFileSync, mkdir = fs.mkdirSync }) {
  const nonce = randomBytes(16).toString("hex");
  const dir = path.join(gateStateDir(commonDir), "runs");
  mkdir(dir, { recursive: true });
  const file = path.join(dir, `${nonce}.json`);
  write(file, `${JSON.stringify({ pid, commit, tree, stage, ...(source ? { source } : {}), startedAt: new Date().toISOString() })}\n`);
  return { nonce, file, env: { [RUN_ENV]: nonce, ...(source ? { [CHECKOUT_ENV]: source.checkout } : {}) } };
}

export function endRun(run, rm = fs.rmSync) {
  if (run?.file) rm(run.file, { force: true });
}

export function requireDoorRun({ env = process.env, commonDir, commit, readFile = (f) => fs.readFileSync(f, "utf8"), alive = pidAlive, command = "this command" }) {
  const refusal = `${command} runs only through the one door: rightkit-gate --to <check|compile|ci> (it runs class A first, then every stage in order)`;
  const found = readDoorRun({ env, commonDir, readFile, alive });
  if (found.problem === "none") return refusal;
  if (found.problem === "unread") return `${refusal}; RK_GATE_RUN names no live door run`;
  if (found.problem === "ended") return `${refusal}; the door run that launched it has ended`;
  if (commit && found.run.commit !== commit) return `${refusal}; the door run is for ${String(found.run.commit).slice(0, 12)}, HEAD is ${commit.slice(0, 12)}`;
  return null;
}

export function readDoorRun({ env = process.env, commonDir, readFile = (f) => fs.readFileSync(f, "utf8"), alive = pidAlive }) {
  const nonce = env[RUN_ENV];
  if (!nonce || !/^[0-9a-f]{32}$/.test(nonce)) return { problem: "none" };
  let run;
  try { run = JSON.parse(readFile(path.join(gateStateDir(commonDir), "runs", `${nonce}.json`))); } catch { return { problem: "unread" }; }
  if (!alive(run.pid)) return { problem: "ended" };
  return { run };
}

function pidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try { process.kill(pid, 0); return true; } catch (e) { return e.code === "EPERM"; }
}

export function receiptKey(commit, app = ".") {
  return app && app !== "." ? `${commit}--${app.replaceAll("_", "_u").replaceAll("/", "__")}` : commit;
}

export function readReceipt({ commonDir, commit, app = ".", readFile = (f) => fs.readFileSync(f, "utf8") }) {
  try {
    const r = JSON.parse(readFile(path.join(gateStateDir(commonDir), "receipts", `${receiptKey(commit, app)}.json`)));
    if (r.schema === RECEIPT_SCHEMA && r.commit === commit && (r.app ?? ".") === (app ?? ".")) return r;
  } catch {  }
  return null;
}

export function writeReceipt({ commonDir, receipt, write = (file, data) => writeFileAtomic(file, data), mkdir = fs.mkdirSync }) {
  const dir = path.join(gateStateDir(commonDir), "receipts");
  mkdir(dir, { recursive: true });
  write(path.join(dir, `${receiptKey(receipt.commit, receipt.app ?? ".")}.json`), `${JSON.stringify(receipt, null, 2)}\n`);
}

export function bindingOf({ tree, lockFiles = {}, gate: explicitGate = null, gateFile, gateJudge = null, readFile = (f) => fs.readFileSync(f), toolchain = {}, executor }) {
  let gate = typeof explicitGate === "string" && explicitGate ? explicitGate : null;
  if (!gate) {
    try {
      const bytes = readFile(gateFile);
      gate = sha256(gateJudge ? Buffer.concat([Buffer.from(bytes), Buffer.from(`\0judge:${gateJudge}`)]) : bytes);
    } catch {  }
  }
  return { tree, locks: Object.fromEntries(Object.entries(lockFiles).map(([k, v]) => [k, sha256(v)]).sort(([a], [b]) => a.localeCompare(b))), gate, toolchain, executor };
}

export function sameBinding(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

export function sameSource(a, b) {
  return Boolean(a && b) && a.tree === b.tree && a.gate === b.gate && JSON.stringify(a.locks) === JSON.stringify(b.locks);
}

export const OUTPUT_CENSUS_LIMIT = 250000;

export function outputCensus(dirs = [], { limit = OUTPUT_CENSUS_LIMIT, readdir = (d) => fs.readdirSync(d, { withFileTypes: true }), stat = (f) => fs.statSync(f) } = {}) {
  const unique = [...new Set(dirs.filter((d) => typeof d === "string" && d))].sort();
  const lines = []; let truncated = false; const missing = [];
  for (const dir of unique) {
    const stack = [""];
    let exists = true;
    while (stack.length && !truncated) {
      const rel = stack.pop();
      let entries;
      try { entries = readdir(path.join(dir, rel)); } catch { if (rel === "") exists = false; continue; }
      for (const e of entries) {
        const next = rel ? `${rel}/${e.name}` : e.name;
        if (e.isDirectory()) { stack.push(next); continue; }
        let size = -1; try { size = stat(path.join(dir, next)).size; } catch {  }
        lines.push(`${dir}\0${next}\0${size}`);
        if (lines.length > limit) { truncated = true; break; }
      }
    }
    if (!exists) missing.push(dir);
  }
  lines.sort();
  return { dirs: unique, entries: lines.length, truncated, missing, digest: sha256(lines.join("\n")) };
}

const COMPILE_ENV = /^(CARGO_(?!HOME$|TARGET_DIR$|BUILD_TARGET_DIR$|REGISTRIES_|NET_|HTTP_|TERM_)|RUSTFLAGS$|RUSTDOCFLAGS$|RUSTC(_|$)|RUSTUP_TOOLCHAIN$)/;
export function compileKeyOf(env = {}) {
  const picked = Object.entries(env).filter(([k, v]) => COMPILE_ENV.test(k) && v !== undefined).sort(([a], [b]) => a.localeCompare(b));
  return sha256(JSON.stringify(picked));
}

export const BUILT_BINARIES_SCHEMA = "built-bin-targets/2";

export function compiledBinaries(builtBins = {}, { platform = process.platform, stat = (f) => fs.statSync(f), readFile = (f) => fs.readFileSync(f) } = {}) {
  const out = [];
  for (const dir of Object.keys(builtBins ?? {}).filter((d) => typeof d === "string" && d).sort()) {
    const entry = builtBins[dir] ?? {};
    if (typeof entry.profile !== "string" || !/^[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)?$/.test(entry.profile) || entry.profile.split("/").some((c) => c === "." || c === "..")) continue;
    for (const bin of [...new Set(entry.bins ?? [])].sort()) {
      const name = `${bin}${platform === "win32" ? ".exe" : ""}`;
      const rel = `${entry.profile}/${name}`;
      const file = path.join(dir, ...rel.split("/"));
      let info = null;
      try { info = stat(file); } catch { info = null; }
      out.push(info?.isFile?.() ? { dir, path: rel, name, size: info.size, sha256: sha256(readFile(file)) } : { dir, path: rel, name, size: null, sha256: null });
    }
  }
  return out;
}

export const BUILT_BINS_RECORD = "rightkit.built-bins/1";

export function builtBinsOfRun({ rows = [], unitOf, placeOf, keyOf = () => null, store = null, binaries = compiledBinaries, note = () => {} }) {
  const built = {};
  const add = (dir, bins, profile) => {
    const prior = built[dir];
    if (prior && prior.profile !== profile) { built[dir] = { profile: null, bins: [] }; return; }
    built[dir] = { profile, bins: [...new Set([...(prior?.bins ?? []), ...bins])].sort() };
  };
  for (const row of rows) {
    if (row?.status !== "pass" || !/^test:rust(?:-serial)?:/.test(String(row.id))) continue;
    const unit = unitOf(row);
    if (!unit?.testLinksBins || !unit.bins?.length) continue;
    const key = keyOf(row);
    if (row.cached !== true) {
      const place = placeOf(row) ?? {};
      if (!place.dir || !place.profile) continue;
      add(place.dir, unit.bins, place.profile);
      if (!key || !store) continue;
      const digests = binaries({ [place.dir]: { profile: place.profile, bins: unit.bins } });
      if (digests.length === new Set(unit.bins).size && digests.every((d) => typeof d.sha256 === "string")) {
        store.write(key, { schema: BUILT_BINS_RECORD, id: String(row.id), dir: place.dir, profile: place.profile, bins: [...new Set(unit.bins)].sort(), sha256: Object.fromEntries(digests.map((d) => [d.name, d.sha256])) });
      }
      continue;
    }
    const record = key && store ? store.read(key)?.row : null;
    if (record?.schema !== BUILT_BINS_RECORD || typeof record.dir !== "string" || typeof record.profile !== "string" || !Array.isArray(record.bins)) {
      note(`${row.id} was answered from the cache and no record of the programs it linked is stored: its programs are not vouched for in this run`);
      continue;
    }
    if ([...new Set(unit.bins)].sort().join("\n") !== [...record.bins].sort().join("\n")) { note(`${row.id}: the stored record names other programs than the unit has now; not vouched for`); continue; }
    const now = binaries({ [record.dir]: { profile: record.profile, bins: record.bins } });
    const changed = now.filter((d) => typeof d.sha256 !== "string" || d.sha256 !== record.sha256?.[d.name]);
    if (now.length !== record.bins.length || changed.length) { note(`${row.id} was answered from the cache and ${changed.map((d) => d.name).join(", ") || "a program"} in ${record.dir} is missing or is not the bytes it linked; not vouched for`); continue; }
    add(record.dir, record.bins, record.profile);
  }
  return built;
}

// AA04 (Pulse Tier 1 t8): `skip` names why no census is taken. On a broker host whose run goes on to the package stage the census
// decides nothing (compileStageReuse answers "rows" or "rerun", and both run the compile stage), yet walking the shared Cargo target
// (153,613 files) and hashing the built programs (244 MB) took 3.9 s while the broker sat idle before the package's first request. A
// record without a census never lets a later compile-only run skip: compileReuseProblem names it and the stage runs again.
export function compileOutputsRecord({ dirs = [], env = {}, builtBins = null, census = outputCensus, binaries = compiledBinaries, skip = null }) {
  if (typeof skip === "string" && skip) return { dirs: [...new Set(dirs.filter((d) => typeof d === "string" && d))].sort(), census: "skipped", skipped: skip, key: compileKeyOf(env) };
  const c = census(dirs);
  const known = builtBins && typeof builtBins === "object" ? Object.fromEntries(Object.entries(builtBins).filter(([dir]) => c.dirs.includes(dir))) : null;
  return { dirs: c.dirs, entries: c.entries, digest: c.digest, truncated: c.truncated, ...(known ? { binaries: binaries(known), binariesOf: BUILT_BINARIES_SCHEMA } : {}), key: compileKeyOf(env) };
}

export function compileReuseProblem(recorded, { env = {}, census = outputCensus } = {}) {
  const out = recorded?.outputs;
  if (out && typeof out === "object" && out.census === "skipped") return `the compile outputs were not censused (${out.skipped ?? "no reason recorded"})`;
  if (!out || typeof out !== "object" || !Array.isArray(out.dirs) || typeof out.digest !== "string") return "the compile result records no outputs";
  if (out.truncated) return "the recorded output census was incomplete";
  if (out.key !== compileKeyOf(env)) return "the compile environment (profile, target or flags) differs from the recorded one";
  const now = census(out.dirs);
  if (now.missing.length) return `output directory ${now.missing[0]} is gone`;
  if (now.truncated) return "the output census is too large to prove";
  if (now.digest !== out.digest || now.entries !== out.entries) return "the compile outputs on disk differ from the recorded census (a required output was removed, replaced or added)";
  return null;
}

export function compileStageReuse({ outputsProblem, executorKind, stages, sealedIntact }) {
  if (outputsProblem) return "rerun";
  return executorKind === "broker" && (stages ?? []).includes("package") && !sealedIntact ? "rows" : "skip";
}

export function sealedFor({ root, commit, platform, readdir = fs.readdirSync, readFile = (f) => fs.readFileSync(f) }) {
  const base = path.join(root, ".right-release", "sealed");
  let ids = [];
  try { ids = readdir(base).filter((id) => id.endsWith(`-${commit.slice(0, 8)}`)); } catch { return null; }
  for (const id of ids.sort()) {
    const file = path.join(base, id, platformDirOf(platform), "release-manifest.json");
    try { const bytes = readFile(file); return { id, manifest: file, digest: sha256(bytes) }; } catch {  }
  }
  return null;
}

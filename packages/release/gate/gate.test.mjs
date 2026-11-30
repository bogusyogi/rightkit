// Unit tests of the fresh gate's pure parts. `node --test packages/release/gate/gate.test.mjs`. No broker, no cargo.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { combineResults, crateResults, packageNameOf, readCargoStream, tripleOfArtifact } from "./crate-results.mjs";
import { cratePlan, osOfTriple, planCalls, planNotes } from "./calls.mjs";

const WIN = "x86_64-pc-windows-msvc"; const LIN = "x86_64-unknown-linux-gnu"; const MAC = "aarch64-apple-darwin";
const line = (o) => JSON.stringify(o);
const artifact = (name, triple, kind = "lib") => line({ reason: "compiler-artifact", package_id: `path+file:///D:/ws/crates/${name}#0.1.0`, target: { kind: [kind], name }, filenames: [`D:\\t\\${triple}\\release\\deps\\lib${name}.rmeta`], fresh: false });
const error = (name, text = "mismatched types") => line({ reason: "compiler-message", package_id: `path+file:///D:/ws/crates/${name}#0.1.0`, target: { kind: ["lib"], name }, message: { level: "error", rendered: `error: ${text}\n` } });
const warning = (name) => line({ reason: "compiler-message", package_id: `path+file:///D:/ws/crates/${name}#0.1.0`, message: { level: "warning", rendered: "warning: unused\n" } });
const finished = (success) => line({ reason: "build-finished", success });

test("package ids of every Cargo spelling give the crate name", () => {
  assert.equal(packageNameOf("path+file:///D:/ws/crates/rightkit-fs#0.4.3"), "rightkit-fs");
  assert.equal(packageNameOf("path+file:///D:/ws/ci/consumers/wv2#wv2-consumer@0.1.0"), "wv2-consumer");
  assert.equal(packageNameOf("registry+https://github.com/rust-lang/crates.io-index#serde@1.0.229"), "serde");
  assert.equal(packageNameOf("rightkit-fs 0.4.3 (path+file:///D:/ws/crates/rightkit-fs)"), "rightkit-fs");
});

test("an artifact's triple comes from its path; no triple in the path means the host", () => {
  assert.equal(tripleOfArtifact([`D:\\t\\${LIN}\\release\\deps\\liba.rmeta`], [WIN, LIN], WIN), LIN);
  assert.equal(tripleOfArtifact(["/t/release/deps/liba.rmeta"], [MAC, LIN], MAC), MAC);
});

test("all crates built: every crate passes", () => {
  const stdout = [artifact("a", WIN), artifact("a", LIN), artifact("b", WIN), artifact("b", LIN), finished(true)].join("\n");
  const r = crateResults({ crates: [{ name: "a", targets: [WIN, LIN] }, { name: "b", targets: [WIN, LIN] }], stdout, stderr: "", exit: 0, host: WIN });
  assert.deepEqual(r.map((x) => x.result), ["passed", "passed"]);
});

test("one crate with an error fails alone; its dependent is not built; an unrelated crate still passes", () => {
  const stdout = [artifact("c", WIN), error("a"), finished(false)].join("\n");
  const r = crateResults({ crates: [{ name: "a", targets: [WIN] }, { name: "b", targets: [WIN] }, { name: "c", targets: [WIN] }], stdout, stderr: "error: could not compile `a` (lib) due to 1 previous error", exit: 101, host: WIN });
  assert.deepEqual(r.map((x) => [x.crate, x.result]), [["a", "failed"], ["b", "not-built"], ["c", "passed"]]);
  assert.match(r[1].detail, /failed in this call: a/);
});

test("a crate that built for one target and not another is not built, not passed", () => {
  const stdout = [artifact("a", WIN), finished(false)].join("\n");
  const r = crateResults({ crates: [{ name: "a", targets: [WIN, LIN] }], stdout, stderr: "", exit: 101, host: WIN });
  assert.equal(r[0].result, "not-built");
  assert.match(r[0].detail, new RegExp(LIN));
});

test("a build-script failure is plain stderr text and still names its crate", () => {
  const stdout = [artifact("b", WIN), finished(false)].join("\n");
  const stderr = "error: failed to run custom build command for `rightkit-tts-qwen-sys v0.1.5 (D:\\ws\\crates\\rightkit-tts-qwen-sys)`";
  const r = crateResults({ crates: [{ name: "rightkit-tts-qwen-sys", targets: [WIN] }, { name: "b", targets: [WIN] }], stdout, stderr, exit: 101, host: WIN });
  assert.deepEqual(r.map((x) => x.result), ["failed", "passed"]);
});

test("warnings do not fail a crate; custom-build artifacts do not count as the crate's artifact", () => {
  const stdout = [warning("a"), artifact("a", WIN, "custom-build"), finished(false)].join("\n");
  const r = crateResults({ crates: [{ name: "a", targets: [WIN] }], stdout, stderr: "", exit: 101, host: WIN });
  assert.equal(r[0].result, "not-built");
});

test("a stream cut short passes nothing; a refusal passes nothing", () => {
  const cut = crateResults({ crates: [{ name: "a", targets: [WIN] }], stdout: artifact("a", WIN), stderr: "", exit: null, host: WIN });
  assert.equal(cut[0].result, "unknown");
  const none = crateResults({ crates: [{ name: "a", targets: [WIN] }], stdout: "", stderr: "", exit: 125, host: WIN });
  assert.equal(none[0].result, "unknown");
  const refused = crateResults({ crates: [{ name: "a", targets: [WIN] }], refusal: "RK_APP_BUILD_IN_PROGRESS: another build holds the app" });
  assert.deepEqual(refused, [{ crate: "a", result: "unknown", detail: "RK_APP_BUILD_IN_PROGRESS: another build holds the app" }]);
});

test("a crate passes a stage only when it passed every call that named it", () => {
  assert.equal(combineResults([{ result: "passed" }, { result: "passed" }]).result, "passed");
  assert.equal(combineResults([{ result: "passed" }, { result: "not-built", detail: "x" }]).result, "not-built");
  assert.equal(combineResults([{ result: "unknown", detail: "u" }, { result: "failed", detail: "f" }]).result, "failed");
  assert.equal(combineResults([]).result, "unknown");
});

test("malformed JSON lines are counted, not fatal", () => {
  const s = readCargoStream({ stdout: `{broken\n${finished(true)}`, targets: [WIN], host: WIN });
  assert.equal(s.malformed, 1); assert.equal(s.finished, true);
});

// ---- the call plan -------------------------------------------------------------------------------------------

const crate = (name, extra = {}) => ({ name, hasLib: true, declaresFeatures: false, ...extra });
const plan = (crates, host = "win32") => planCalls({ crates, host, hostTriple: host === "win32" ? WIN : host === "darwin" ? MAC : LIN });

test("plain crates: three together calls on host target only; lint is single native target", () => {
  const calls = plan([crate("a"), crate("b"), crate("c")]);
  assert.deepEqual(calls.map((c) => c.id), ["lint:default:win32", "test-build:default", "docs:default"]);
  for (const c of calls) assert.deepEqual(c.crates.map((x) => x.name), ["a", "b", "c"]);
  for (const c of calls) assert.equal(c.args.filter((a) => a === "--target").length, 1, `${c.id} names exactly one target`);
  assert.equal(calls[0].args[calls[0].args.indexOf("--target") + 1], WIN);
  assert.deepEqual(calls[0].args.slice(-3), ["--", "-D", "warnings"]);
  assert.ok(calls[0].args.includes("--message-format=json") && calls[2].args.includes("--message-format=json"));
});

test("216 plain crates are still three calls: the call count does not grow with the crate count", () => {
  const many = Array.from({ length: 216 }, (_, i) => crate(`c${String(i).padStart(3, "0")}`));
  assert.equal(plan(many).length, 3);
});

test("a crate limited to some platforms is kept on its host targets and skipped off hosts it does not run on", () => {
  const limited = crate("sys", { platforms: ["darwin", "win32"] });
  const calls = plan([crate("a"), limited]);
  const lint = calls.filter((c) => c.stage === "lint");
  assert.deepEqual(lint.map((c) => [c.crates.map((x) => x.name), c.crates[0].targets]), [[["a", "sys"], [WIN]]]);
  assert.equal(plan([limited], "linux").length, 0);
  assert.deepEqual(planNotes({ crates: [limited], host: "linux" }).notOnThisHost, ["sys"]);
});

test("a crate with features and no config gets default and --all-features, both together with its peers", () => {
  const calls = plan([crate("a", { declaresFeatures: true }), crate("b", { declaresFeatures: true }), crate("c")]);
  const all = calls.find((c) => c.id === "lint:all-features:win32");
  assert.deepEqual(all.crates.map((x) => x.name), ["a", "b"]);
  assert.ok(all.args.includes("--all-features"));
  assert.ok(calls.filter((c) => c.round === "all-features").every((c) => c.stage === "lint"), "all-features is lint only");
});

test("declared feature sets: each is its own single-crate call set on native host target only", () => {
  const db = crate("db", { declaresFeatures: true, config: { featureSets: [["--features", "bundled"], ["--features", "sqlcipher-libtomcrypt"]], checkFeatureSets: [{ features: ["--features", "sqlcipher-system"], hosts: ["darwin", "linux"], hostsReason: "needs system crypto" }] } });
  const win = plan([db]);
  assert.deepEqual(win.map((c) => c.id), ["lint:db[bundled]:win32", "test-build:db[bundled]", "docs:db[bundled]", "lint:db[sqlcipher-libtomcrypt]:win32", "test-build:db[sqlcipher-libtomcrypt]", "docs:db[sqlcipher-libtomcrypt]"]);
  assert.ok(!win.some((c) => c.round === "default"), "a crate that declares sets without [] is not in the default round");
  const mac = plan([db], "darwin");
  const scoped = mac.filter((c) => c.id.startsWith("lint:db[sqlcipher-system]"));
  assert.deepEqual(scoped.map((c) => c.crates[0].targets), [[MAC]], "a host-scoped set is linted for its own OS only");
});

test("unlinted features: no --all-features call, and the reason is carried to the summary", () => {
  const qa = crate("qa", { declaresFeatures: true, config: { unlintedFeatures: { "wv2-0_38": "cannot type-check against Tauri 2.12 in this workspace" } } });
  assert.ok(!plan([qa]).some((c) => c.args.includes("--all-features")));
  assert.deepEqual(planNotes({ crates: [qa], host: "win32" }).notLinted, { qa: { "wv2-0_38": "cannot type-check against Tauri 2.12 in this workspace" } });
});

test("a crate with no library gets no docs call; consumer manifests are their own lint call in their own directory", () => {
  const bin = crate("tool", { hasLib: false, config: { consumerRows: [{ manifestPath: "ci/consumers/wv2-0_39/Cargo.toml", args: ["--features", "qa"], locked: true }] } });
  const calls = plan([bin]);
  assert.ok(!calls.some((c) => c.stage === "docs"));
  const consumer = calls.find((c) => c.id === "lint:consumer:ci/consumers/wv2-0_39");
  assert.equal(consumer.cwd, "ci/consumers/wv2-0_39");
});

test("the real ci/gate.config.json plans without error on every host, and the together calls carry almost every crate", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
  const config = JSON.parse(fs.readFileSync(path.join(root, "ci", "gate.config.json"), "utf8")).rust;
  const names = fs.readdirSync(path.join(root, "crates")).filter((d) => fs.existsSync(path.join(root, "crates", d, "Cargo.toml")));
  const crates = names.map((name) => {
    const manifest = fs.readFileSync(path.join(root, "crates", name, "Cargo.toml"), "utf8");
    const features = /^\[features\]\s*$([\s\S]*?)(?=^\[|\Z)/m.exec(manifest)?.[1] ?? "";
    const declaresFeatures = features.split(/\r?\n/).some((l) => /^\s*[A-Za-z0-9_-]+\s*=/.test(l) && !/^\s*default\s*=/.test(l));
    return { name, hasLib: fs.existsSync(path.join(root, "crates", name, "src", "lib.rs")) || /^\[lib\]/m.test(manifest), declaresFeatures, platforms: config[name]?.platforms, config: config[name] };
  });
  for (const host of ["win32", "darwin", "linux"]) {
    const calls = plan(crates, host);
    const together = calls.filter((c) => c.round === "default" || c.round === "all-features");
    const single = calls.length - together.length;
    const biggest = Math.max(...together.map((c) => c.crates.length));
    assert.ok(together.length <= 16, `${host}: ${together.length} together calls`);
    assert.ok(biggest >= names.length * 0.8, `${host}: the largest together call names ${biggest} of ${names.length} crates`);
    assert.ok(calls.length < 500, `${host}: ${calls.length} calls`);
    console.log(`${host}: ${names.length} crates -> ${calls.length} calls (${together.length} together, largest names ${biggest} crates; ${single} single-crate feature or consumer calls)`);
  }
});

// ---- running the calls ---------------------------------------------------------------------------------------
import os from "node:os";
import { callKey, fileStore, restrictCall, resultsByCrate, runCalls } from "./run-calls.mjs";

const IDENT = { toolchain: "1.99.1", host: "win32", broker: "rustright-f448a440" };
/** The content digest of a call that reads the same thing in every test that does not care. */
const SAME = () => "c".repeat(64);
/** A fake broker: `red` crates produce an error, crates depending on a red crate (`deps`) produce no artifact, every job is recorded. */
function fakeBroker({ red = [], deps = {} } = {}) {
  const sent = [];
  const send = (call) => {
    sent.push(call);
    const lines = []; let failed = false; const stderr = [];
    for (const c of call.crates) {
      if (red.includes(c.name)) { lines.push(error(c.name)); stderr.push(`error: could not compile \`${c.name}\` (lib) due to 1 previous error`); failed = true; continue; }
      if ((deps[c.name] ?? []).some((d) => red.includes(d))) { failed = true; continue; }
      for (const t of c.targets) lines.push(artifact(c.name, t));
    }
    lines.push(finished(!failed));
    return { status: failed ? 101 : 0, stdout: lines.join("\n"), stderr: stderr.join("\n"), requestId: `job-${sent.length}`, receipt: `/r/job-${sent.length}.json`, receiptSha256: "0".repeat(64) };
  };
  return { send, sent };
}
const tmpStore = () => fileStore(fs.mkdtempSync(path.join(os.tmpdir(), "gate-calls-")));

test("a clean run sends each call once; the same commit again sends nothing", () => {
  const calls = plan([crate("a"), crate("b"), crate("c")]);
  const store = tmpStore(); const broker = fakeBroker();
  const first = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: broker.send, store, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.deepEqual(first.counts, { calls: 3, ran: 3, skipped: 0, jobs: 3, greenReruns: 0, notRemembered: 0 });
  const second = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: broker.send, store, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.deepEqual(second.counts, { calls: 3, ran: 0, skipped: 3, jobs: 0, greenReruns: 0, notRemembered: 0 });
  assert.equal(broker.sent.length, 3, "the rerun reached the broker zero times");
  assert.ok(second.outcomes.every((o) => o.results.every((r) => r.result === "passed") && o.evidence?.requestId));
});

test("what a call reads decides reuse: the same content on another commit sends nothing, other content sends every call again", () => {
  const calls = plan([crate("a")]); const store = tmpStore(); const broker = fakeBroker();
  const run = (contentOf, identity = IDENT) => runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: broker.send, store, identity, hostTriple: WIN, contentOf });
  run(SAME);
  assert.equal(run(SAME, { ...IDENT, commit: "b".repeat(40) }).counts.ran, 0, "a commit is not part of the key");
  assert.equal(run(() => "d".repeat(64)).counts.ran, 3, "other content is another key");
  assert.notEqual(callKey(calls[0], IDENT, {}, SAME()), callKey(calls[0], { ...IDENT, broker: "other" }, {}, SAME()));
  assert.notEqual(callKey(calls[0], IDENT, {}, SAME()), callKey(calls[0], IDENT, {}, "d".repeat(64)));
  assert.equal(callKey(calls[0], IDENT, {}, SAME()), callKey(calls[0], { ...IDENT, commit: "b".repeat(40), gate: "anything" }, {}, SAME()), "neither the commit nor a hash of the gate folder is in the key");
  assert.throws(() => callKey(calls[0], { ...IDENT, broker: "" }, {}, SAME()), /identity\.broker/);
  assert.throws(() => callKey(calls[0], IDENT, {}, undefined), /content is missing/);
  assert.throws(() => runCalls({ calls, send: broker.send, store, identity: IDENT, hostTriple: WIN }), /needs contentOf/);
  assert.match(fs.readFileSync(new URL("./run-calls.mjs", import.meta.url), "utf8"), /v: 3, schema: CALL_KEY_SCHEMA/);
});

test("one red crate fails alone: its dependent is not built, every other crate passes with signed evidence from a job that exited 0", () => {
  const calls = plan([crate("a"), crate("b"), crate("c"), crate("d")]).filter((c) => c.id === "lint:default:win32");
  const broker = fakeBroker({ red: ["a"], deps: { b: ["a"] } });
  const { outcomes, counts } = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: broker.send, store: tmpStore(), identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.deepEqual(outcomes[0].results.map((r) => [r.crate, r.result]), [["a", "failed"], ["b", "not-built"], ["c", "passed"], ["d", "passed"]]);
  assert.deepEqual(counts, { calls: 1, ran: 1, skipped: 0, jobs: 2, greenReruns: 1, notRemembered: 0 });
  assert.deepEqual(broker.sent[1].crates.map((c) => c.name), ["c", "d"], "the second job names only the crates that passed");
  assert.deepEqual(broker.sent[1].args.filter((a, i, all) => all[i - 1] === "-p"), ["c", "d"]);
  assert.equal(outcomes[0].evidence.requestId, "job-2"); assert.equal(outcomes[0].jobs[1].exit, 0);
  const by = resultsByCrate(outcomes);
  assert.equal(by.c.lint.result, "passed"); assert.equal(by.c.lint.evidence[0].requestId, "job-2");
  assert.equal(by.a.lint.result, "failed"); assert.equal(by.b.lint.result, "not-built"); assert.equal(by.a.lint.evidence.length, 0);
});

test("a red call is never remembered: the next run sends it again; the green rerun is remembered under its own key", () => {
  const calls = plan([crate("a"), crate("c")]).filter((c) => c.id === "lint:default:win32");
  const store = tmpStore();
  runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: fakeBroker({ red: ["a"] }).send, store, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  const fixed = fakeBroker();
  const after = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: fixed.send, store, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.equal(after.counts.ran, 1, "the call that had a red crate runs again");
  assert.ok(store.get(callKey(restrictCall(calls[0], ["c"]), IDENT, {}, SAME())), "the green-only call was remembered");
});

test("a refused call and a job that exits non-zero with nothing attributed prove nothing", () => {
  const calls = plan([crate("a")]).filter((c) => c.id === "lint:default:win32");
  const refused = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: () => ({ status: 125, stdout: "", stderr: "", refusal: { code: "RK_APP_BUILD_IN_PROGRESS", message: "busy" } }), store: tmpStore(), identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.equal(refused.outcomes[0].results[0].result, "unknown"); assert.equal(refused.outcomes[0].evidence, null);
  const odd = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: (c) => ({ status: 101, stdout: [...c.crates.flatMap((x) => x.targets.map((t) => artifact(x.name, t))), finished(false)].join("\n"), stderr: "" }), store: tmpStore(), identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.equal(odd.outcomes[0].results[0].result, "unknown");
});

test("restricting a call keeps everything but the dropped crates, including what follows --", () => {
  const call = plan([crate("a"), crate("b"), crate("c")])[0];
  const r = restrictCall(call, ["b"]);
  assert.deepEqual(r.args.filter((a, i, all) => all[i - 1] === "-p"), ["b"]);
  assert.deepEqual(r.args.slice(-3), ["--", "-D", "warnings"]);
  assert.deepEqual(r.args.filter((a) => a !== "-p" && !["a", "b", "c"].includes(a)), call.args.filter((a) => a !== "-p" && !["a", "b", "c"].includes(a)));
});

// ---- the compile stage end to end (fake broker, real files) ---------------------------------------------------
import { compileTogether, crateInfo, gateIdentity as gateIdentityReal, targetsFor, unitResult, UNIT_RESULT_SCHEMA } from "./compile.mjs";
import { libtestSummary, runTests } from "./tests.mjs";

function fakeSnapshot(crates) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gate-snap-"));
  for (const [name, { lib = true, features = "" } = {}] of Object.entries(crates)) {
    fs.mkdirSync(path.join(dir, "crates", name, "src"), { recursive: true });
    fs.writeFileSync(path.join(dir, "crates", name, "Cargo.toml"), `[package]\nname = "${name}"\nversion = "0.1.0"\n${features ? `\n[features]\n${features}\n` : ""}`);
    fs.writeFileSync(path.join(dir, "crates", name, "src", lib ? "lib.rs" : "main.rs"), "");
  }
  return dir;
}
/** A fake broker that also writes a receipt file listing one test program per crate for test-build calls. */
function fakeSeam({ red = [], deps = {} } = {}) {
  const base = fakeBroker({ red, deps }); const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gate-rcpt-"));
  const send = (call) => {
    const r = base.send(call);
    const file = path.join(dir, `${r.requestId}.json`);
    const built = call.stage === "test-build" && r.status === 0 ? call.crates.map((c) => ({ path: path.join(dir, `${c.name}.exe`), sha256: "ab".repeat(32), package_id: `path+file:///s/crates/${c.name}#0.1.0`, target: c.name, kind: "lib" })) : null;
    fs.writeFileSync(file, JSON.stringify({ id: r.requestId, testExecutables: built, environment: { forwarded: [] }, provenance: { payload: { broker: { brokerDigest: TEST_BROKER } } } }));
    return { ...r, receipt: file };
  };
  return { send, sent: base.sent };
}
const fakeTests = ({ failing = [] } = {}) => async ({ executables, crates }) => ({ byCrate: Object.fromEntries(crates.map((c) => [c.name, Array.isArray(executables) && executables.some((e) => e.target === c.name) ? (failing.includes(c.name) ? { result: "failed", detail: "1 test failed", programs: 1, passed: 0, failed: 1, ignored: 0 } : { result: "passed", detail: "", programs: 1, passed: 3, failed: 0, ignored: 0 }) : { result: "unknown", detail: "no program listed", programs: 0, passed: 0, failed: 0, ignored: 0 }])), counts: { programs: crates.length, ran: crates.length, cached: 0 } });
const TEST_BROKER = "f".repeat(64);
const testIdentity = (o) => ({ ...gateIdentityReal(o), broker: TEST_BROKER, brokerKnown: true });
const compile = (snapshot, crates, seam, extra = {}) => compileTogether({ identityOf: testIdentity, askBroker: () => TEST_BROKER, snapshot, commit: "c".repeat(40), crates, platform: "win32", arch: "x64", client: null, verdictFile: path.join(snapshot, "verdict.json"), storeDir: path.join(snapshot, ".calls"), send: seam.send, runTestsWith: fakeTests(extra.tests), ...extra });

test("crate facts are read from the snapshot: library, declared features, config", () => {
  const snap = fakeSnapshot({ a: {}, b: { lib: false, features: 'default = []\nextra = []' } });
  assert.deepEqual([crateInfo(snap, "a").hasLib, crateInfo(snap, "a").declaresFeatures], [true, false]);
  assert.deepEqual([crateInfo(snap, "b").hasLib, crateInfo(snap, "b").declaresFeatures], [false, true]);
  assert.equal(crateInfo(snap, "a", { a: { quietTests: true, alsoSerial: true } }).quiet, true);
  assert.deepEqual(targetsFor("win32", "x64"), { hostTriple: WIN, otherTriples: [] });
});

test("compile stage, all green: exit 0, three native broker jobs for any number of crates, every crate passed with tests; rerun sends nothing", async () => {
  const snap = fakeSnapshot({ a: {}, b: {}, c: {}, d: {} }); const seam = fakeSeam();
  const run = await compile(snap, ["a", "b", "c", "d"], seam);
  assert.equal(run.code, 0); assert.equal(run.counts.jobs, 3);
  assert.ok(Object.values(run.byCrate).every((v) => v.result === "passed" && v.stages.tests.result === "passed"));
  const again = await compile(snap, ["a", "b", "c", "d"], seam);
  assert.equal(again.code, 0); assert.equal(again.counts.jobs, 0); assert.equal(again.counts.skipped, 3);
  assert.equal(seam.sent.length, 3);
});

test("every call that must run is with the broker before any result is awaited; a remembered call is looked up first and never sent", async () => {
  const { runCallsAsync } = await import("./run-calls.mjs");
  const calls = plan([crate("a"), crate("b")]); const broker = fakeBroker(); const store = tmpStore(); const events = []; const release = [];
  const common = { calls, store, identity: IDENT, hostTriple: WIN, contentOf: SAME, forwarded: () => [], signedBroker: (job, id) => id.broker };
  const send = (call) => { events.push(`send ${call.id}`); return new Promise((resolve) => release.push(() => resolve(broker.send(call)))); };
  const pending = runCallsAsync({ ...common, send, onCall: (o) => { events.push(`done ${o.call.id}`); } });
  // The call returned its promise: every send has already been made, none has been answered.
  assert.deepEqual(events, calls.map((c) => `send ${c.id}`), "all submitted, in plan order, before a result");
  release.reverse().forEach((go) => go()); // answered in the opposite order
  const first = await pending;
  assert.deepEqual(first.outcomes.map((o) => o.call.id), calls.map((c) => c.id), "outcomes stay in plan order");
  assert.deepEqual(first.counts, { calls: 3, ran: 3, skipped: 0, jobs: 3, greenReruns: 0, notRemembered: 0 });
  // Same content again: every lookup happens, nothing is sent.
  const sent = []; const again = await runCallsAsync({ ...common, send: (c) => { sent.push(c.id); return broker.send(c); } });
  assert.equal(sent.length, 0); assert.equal(again.counts.skipped, 3);
  // One call's send throwing does not stop the others from finishing; the first error is raised after they all ended.
  const done = []; const store2 = tmpStore();
  await assert.rejects(runCallsAsync({ ...common, store: store2, send: (c) => (c.stage === "docs" ? Promise.reject(new Error("pipe closed")) : Promise.resolve(broker.send(c))), onCall: (o) => { done.push(o.call.id); } }), /pipe closed/);
  assert.equal(done.length, 2);
});

test("a red call's green rerun still goes out once, inside that call's own flow, while the other calls are with the broker", async () => {
  const { runCallsAsync } = await import("./run-calls.mjs");
  const redCall = plan([crate("a"), crate("c")]).find((c) => c.id === "lint:default:win32");
  const cleanCall = { ...redCall, id: "lint:c-only", crates: redCall.crates.filter((x) => x.name === "c"), args: restrictCall(redCall, ["c"]).args };
  const calls = [redCall, cleanCall];
  const broker = fakeBroker({ red: ["a"] }); const order = [];
  const send = async (call) => { order.push(call.id); return broker.send(call); };
  const { outcomes, counts } = await runCallsAsync({ calls, send, store: tmpStore(), identity: IDENT, hostTriple: WIN, contentOf: SAME, forwarded: () => [], signedBroker: (job, id) => id.broker });
  assert.deepEqual(order.slice(0, 2), ["lint:default:win32", "lint:c-only"], "both calls submitted before the rerun");
  assert.ok(order.includes("lint:default:win32:green")); assert.equal(order.filter((x) => x.endsWith(":green")).length, 1);
  assert.equal(counts.greenReruns, 1); assert.deepEqual(outcomes[0].results.map((r) => [r.crate, r.result]), [["a", "failed"], ["c", "passed"]]);
});

test("a call that waits for another is sent only after that call's flow, onCall included, has ended", async () => {
  const { runCallsAsync } = await import("./run-calls.mjs");
  const { testBuildWaits } = await import("./compile.mjs");
  const base = plan([crate("a"), crate("b")]);
  const tb = base.find((c) => c.id === "test-build:default");
  const second = { ...tb, id: "test-build:a[x]", round: "a[x]", crates: [{ name: "a", targets: [WIN] }], args: ["test", "-p", "a", "--features", "x", "--target", WIN, "--locked"] };
  const other = { ...tb, id: "test-build:b[y]", round: "b[y]", crates: [{ name: "b", targets: [WIN] }], args: ["test", "-p", "b", "--features", "y", "--target", WIN, "--locked"] };
  const lint = base.find((c) => c.stage === "lint");
  const calls = [tb, lint, second, other];
  // The rule: only a test build, only behind earlier test builds that share a crate.
  assert.deepEqual(calls.map((c, i) => testBuildWaits(c, i, calls)), [[], [], [0], [0]]);
  assert.deepEqual(testBuildWaits(lint, 1, calls), []);
  const broker = fakeBroker(); const events = [];
  const send = (c) => { events.push(`send ${c.id}`); return Promise.resolve(broker.send(c)); };
  const onCall = async (o) => { events.push(`start ${o.call.id}`); await new Promise((r) => setTimeout(r, 15)); events.push(`end ${o.call.id}`); };
  await runCallsAsync({ calls, send, onCall, waitsFor: (c, i, all) => (c === second ? [0] : []), store: null, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.ok(events.indexOf(`end ${tb.id}`) < events.indexOf(`send ${second.id}`), events.join(" > "));
  assert.ok(events.indexOf(`send ${other.id}`) < events.indexOf(`end ${tb.id}`), "a call that waits for nothing is not held back");
});

test("a test build's programs run when its own result is in, before the other calls' results are, and the run still ends green", async () => {
  const snap = fakeSnapshot({ a: {} }); const seam = fakeSeam(); const order = []; const held = [];
  const send = (call) => new Promise((resolve) => { order.push(`sent ${call.id}`); const answer = () => resolve(seam.send(call)); if (call.stage === "test-build") answer(); else held.push(answer); });
  const tests = fakeTests();
  const run = await compileTogether({ identityOf: testIdentity, askBroker: () => TEST_BROKER, snapshot: snap, commit: "c".repeat(40), crates: ["a"], platform: "win32", arch: "x64", client: null, verdictFile: path.join(snap, "verdict.json"), storeDir: path.join(snap, ".calls"), send,
    // The other calls are answered only from inside the test run: the tests must therefore have started before their results existed.
    runTestsWith: async (input) => { order.push("tests"); held.splice(0).forEach((answer) => answer()); return tests(input); } });
  assert.equal(run.code, 0);
  const at = order.indexOf("tests");
  assert.equal(order.slice(0, at).filter((x) => x.startsWith("sent ")).length, 3, `every call was sent before the tests ran: ${order.join(" > ")}`);
  assert.equal(order.slice(at).filter((x) => x.startsWith("sent ")).length, 0);
});

test("the content a remembered call is tied to is read once per run, from the commit's content; when it cannot be read nothing is remembered", async () => {
  const snap = fakeSnapshot({ a: {} }); const seam = fakeSeam(); const lines = [];
  const failing = async () => { throw new Error("git cat-file exited 128"); };
  const run = await compile(snap, ["a"], seam, { out: (l) => lines.push(l), indexOf: failing });
  assert.equal(run.code, 0); assert.ok(lines.some((l) => /nothing is remembered or reused in this run: what the calls read cannot be taken from the commit \(git cat-file exited 128\)/.test(l)), lines.join(" | "));
  assert.equal((await compile(snap, ["a"], seam, { indexOf: failing })).counts.skipped, 0);
  // A new commit with the same crate content reuses the calls of the old one.
  const first = await compile(snap, ["a"], fakeSeam(), { commit: "1".repeat(40) });
  const reused = fakeSeam(); const second = await compile(snap, ["a"], reused, { commit: "2".repeat(40) });
  assert.equal(first.code, 0); assert.equal(second.counts.skipped, 3); assert.equal(reused.sent.length, 0);
  // Another file of the crate: every call runs again.
  fs.writeFileSync(path.join(snap, "crates", "a", "src", "lib.rs"), "pub fn x() {}\n");
  const changed = fakeSeam(); const third = await compile(snap, ["a"], changed, { commit: "3".repeat(40) });
  assert.equal(third.counts.skipped, 0); assert.equal(changed.sent.length, 3);
});

test("a send aborted before the client starts submits nothing and is a settled refusal", async () => {
  const { runSeamCargoCallAsync } = await import("./send-async.mjs");
  const controller = new AbortController(); controller.abort();
  const env = { RUSTRIGHT_GATE_COMMIT: "a".repeat(40), RUSTRIGHT_CLASS_A: path.resolve("/nonexistent/verdict.json") };
  const r = await runSeamCargoCallAsync(["clippy", "-p", "a"], { cwd: path.resolve("/s"), env, signal: controller.signal, spawn: () => { throw new Error("must not be spawned"); } });
  assert.equal(r.result.refusal.code, "CANCELLED"); assert.equal(r.ledger.settled, true); assert.equal(r.ledger.status, "refused");
  await assert.rejects(runSeamCargoCallAsync(["clippy"], { cwd: path.resolve("/s"), env: {}, spawn: () => { throw new Error("no"); } }), /no seam/);
});

test("compile stage, one red crate: exit 1, the red crate fails, its dependent is not built, the others pass with their own result file", async () => {
  const snap = fakeSnapshot({ a: {}, b: {}, c: {}, d: {} }); const seam = fakeSeam({ red: ["a"], deps: { b: ["a"] } });
  const run = await compile(snap, ["a", "b", "c", "d"], seam);
  assert.equal(run.code, 1);
  assert.deepEqual(Object.fromEntries(Object.entries(run.byCrate).map(([k, v]) => [k, v.result])), { a: "failed", b: "not-built", c: "passed", d: "passed" });
  const file = unitResult({ selector: "cargo:c", commit: "c".repeat(40), tree: "t", platform: "win32", crate: "c", run });
  assert.equal(file.schema, UNIT_RESULT_SCHEMA); assert.equal(file.result, "passed");
  assert.ok(file.calls.length === 3 && file.calls.every((c) => c.result === "passed" && c.evidence?.requestId), "each call that named the unit carries the job that proves it");
  assert.ok(file.calls.every((c) => c.id !== undefined && Array.isArray(c.args)));
  assert.equal(unitResult({ selector: "cargo:a", commit: "c".repeat(40), tree: "t", platform: "win32", crate: "a", run }).result, "failed");
});

test("compile stage: a failing test fails only its crate", async () => {
  const snap = fakeSnapshot({ a: {}, b: {} }); const run = await compile(snap, ["a", "b"], fakeSeam(), { tests: { failing: ["b"] } });
  assert.equal(run.code, 1);
  assert.equal(run.byCrate.a.result, "passed"); assert.equal(run.byCrate.b.result, "failed"); assert.equal(run.byCrate.b.stages.tests.result, "failed");
});

test("test programs: the receipt's sha256 must match the file; ignored-only crates fail unless allowed; results are per crate", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gate-tests-"));
  const exe = (name) => ({ path: path.join(dir, `${name}.exe`), sha256: "11".repeat(32), package_id: `path+file:///s/crates/${name}#0.1.0`, target: name });
  const outputs = { ok: "test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured\n", ign: "test result: ok. 0 passed; 0 failed; 2 ignored; 0 measured\n", bad: "test result: FAILED. 1 passed; 1 failed; 0 ignored\n" };
  const spawn = (file) => {
    const name = path.basename(file, ".exe"); const listeners = {};
    const child = { stdout: { on: (_, f) => f(outputs[name] ?? "") }, stderr: { on: () => {} }, on: (ev, f) => { listeners[ev] = f; if (ev === "close") setImmediate(() => f(name === "bad" ? 101 : 0, null)); }, kill: () => {} };
    return child;
  };
  const crates = ["ok", "ign", "bad", "tampered"].map((name) => ({ name, dir }));
  const r = await runTests({ executables: ["ok", "ign", "bad", "tampered"].map(exe), crates, spawn, hashOf: (f) => (f.includes("tampered") ? "22".repeat(32) : "11".repeat(32)) });
  assert.deepEqual(Object.fromEntries(Object.entries(r.byCrate).map(([k, v]) => [k, v.result])), { ok: "passed", ign: "failed", bad: "failed", tampered: "failed" });
  assert.match(r.byCrate.ign.detail, /2 test\(s\) ignored and this crate is not named as allowed to ignore tests \(0 passed/); assert.match(r.byCrate.tampered.detail, /sha256 differs/);
  // GC-A08: an ignored test blocks its unit whatever else passed (4 passed, 1 ignored was a pass before this was fixed); a unit with no test at all qualifies.
  const more = { mixed: "test result: ok. 4 passed; 0 failed; 1 ignored; 0 measured\n", empty: "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured\n" };
  const spawn2 = (file) => { const name = path.basename(file, ".exe"); return { stdout: { on: (_, f) => f(more[name] ?? "") }, stderr: { on: () => {} }, on: (ev, f) => { if (ev === "close") setImmediate(() => f(0, null)); }, kill: () => {} }; };
  const m = await runTests({ executables: ["mixed", "empty"].map(exe), crates: ["mixed", "empty"].map((name) => ({ name, dir })), spawn: spawn2, hashOf: () => "11".repeat(32) });
  assert.equal(m.byCrate.mixed.result, "failed"); assert.match(m.byCrate.mixed.detail, /1 test\(s\) ignored .* \(4 passed/); assert.equal(m.byCrate.mixed.ignored, 1);
  assert.equal(m.byCrate.empty.result, "passed");
  const named = await runTests({ executables: [exe("mixed")], crates: [{ name: "mixed", dir, allowIgnored: true }], spawn: spawn2, hashOf: () => "11".repeat(32) });
  assert.equal(named.byCrate.mixed.result, "passed"); assert.equal(named.byCrate.mixed.ignored, 1, "the count stays in the result");
  // A crate is named only by a written reason in ci/gate.config.json, as on the per-crate rows: true or an empty string names nothing.
  const info = (allowIgnored) => crateInfo("/s", "a", { a: { allowIgnored } }, { readFile: () => "[package]\nname = 'a'\n", exists: () => true }).allowIgnored;
  assert.equal(info("needs a signed-in account; rightkit#1"), true); assert.equal(info(true), false); assert.equal(info("  "), false); assert.equal(info(undefined), false);
  const allowed = await runTests({ executables: [exe("ign")], crates: [{ name: "ign", dir, allowIgnored: true }], spawn, hashOf: () => "11".repeat(32) });
  assert.equal(allowed.byCrate.ign.result, "passed");
  const none = await runTests({ executables: null, crates: [{ name: "ok", dir }] });
  assert.equal(none.byCrate.ok.result, "unknown");
  assert.deepEqual(libtestSummary(outputs.ok + outputs.bad), { passed: 5, failed: 1, ignored: 0, lines: 2 });
});

// ---- the publisher reads the unit result ----------------------------------------------------------------------
import { compileReportProblems } from "../publish-local-cargo.mjs";

test("the publisher admits a passed unit result and refuses a red, misbound or evidence-less one", async () => {
  const snap = fakeSnapshot({ a: {}, c: {} }); const commit = "c".repeat(40);
  const run = await compile(snap, ["a", "c"], fakeSeam({ red: ["a"] }));
  const good = unitResult({ selector: "cargo:c", commit, tree: "t1", platform: "win32", crate: "c", run });
  assert.deepEqual(compileReportProblems(good, { name: "c", version: "0.1.0", commit, tree: "t1" }), []);
  assert.ok(compileReportProblems(unitResult({ selector: "cargo:a", commit, tree: "t1", platform: "win32", crate: "a", run }), { name: "a", version: "0.1.0", commit, tree: "t1" }).length > 0, "the red crate is refused");
  assert.match(compileReportProblems(good, { name: "c", version: "0.1.0", commit: "d".repeat(40), tree: "t1" }).join(";"), /commit/);
  assert.match(compileReportProblems(good, { name: "c", version: "0.1.0", commit, tree: "other" }).join(";"), /tree/);
  assert.match(compileReportProblems(good, { name: "x", version: "0.1.0", commit, tree: "t1" }).join(";"), /unit is/);
  const stripped = { ...good, calls: good.calls.map((c) => ({ ...c, evidence: null })) };
  assert.match(compileReportProblems(stripped, { name: "c", version: "0.1.0", commit, tree: "t1" }).join(";"), /no broker job/);
  const noTests = { ...good, stages: { ...good.stages, tests: { result: "unknown" } } };
  assert.match(compileReportProblems(noTests, { name: "c", version: "0.1.0", commit, tree: "t1" }).join(";"), /stage tests/);
});

// ---- consumer manifests ---------------------------------------------------------------------------------------
test("the same consumer manifest declared by three crates is one call; it is judged whole", () => {
  const row = { manifestPath: "ci/consumers/wv2-0_39/Cargo.toml", args: ["--features", "qa"], locked: true };
  const crates = ["qa", "qa-driver", "shell"].map((n) => crate(n, { config: { consumerRows: [row] } }));
  const calls = plan(crates).filter((c) => c.consumer);
  assert.equal(calls.length, 1); assert.deepEqual(calls[0].crates.map((c) => c.name), ["qa", "qa-driver", "shell"]);
  // The consumer's own package fails; the named crates built fine. The call still fails for all of them.
  const stdout = [artifact("qa", WIN), artifact("qa-driver", WIN), artifact("shell", WIN), error("wv2-0_39-consumer", "unused import"), finished(false)].join("\n");
  const red = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: () => ({ status: 101, stdout, stderr: "", requestId: "j1", receiptSha256: "0".repeat(64) }), store: null, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.deepEqual(red.outcomes[0].results.map((r) => r.result), ["failed", "failed", "failed"]);
  assert.match(red.outcomes[0].results[0].detail, /wv2-0_39-consumer/);
  const ok = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send: () => ({ status: 0, stdout: finished(true), stderr: "", requestId: "j2", receiptSha256: "0".repeat(64) }), store: null, identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.deepEqual(ok.outcomes[0].results.map((r) => r.result), ["passed", "passed", "passed"]);
  assert.equal(ok.outcomes[0].evidence.requestId, "j2");
});

test("a call the seam marks EXIT (Cargo ran and failed) is read as a build result: the red crate fails, the green ones get their rerun", () => {
  const calls = plan([crate("a"), crate("c"), crate("d")]).filter((c) => c.id === "lint:default:win32");
  const base = fakeBroker({ red: ["a"] });
  const send = (call) => { const r = base.send(call); return r.status === 0 ? r : { ...r, refusal: { code: "EXIT", message: `exit ${r.status}` } }; };
  const { outcomes, counts } = runCalls({ forwarded: () => [], signedBroker: (job, id) => id.broker, calls, send, store: tmpStore(), identity: IDENT, hostTriple: WIN, contentOf: SAME });
  assert.deepEqual(outcomes[0].results.map((r) => [r.crate, r.result]), [["a", "failed"], ["c", "passed"], ["d", "passed"]]);
  assert.equal(counts.greenReruns, 1); assert.equal(outcomes[0].evidence.requestId, "job-2");
});

test("a test program never inherits a credential-named variable; assets are required unless the crate is asset-gated (loop review 11, D1)", async () => {
  const { EventEmitter } = await import("node:events");
  const { testProgramEnv, CREDENTIAL_NAME } = await import("../test-env.mjs");
  const seen = [];
  const spawn = (file, args, options) => {
    seen.push({ file, env: options.env });
    const child = new EventEmitter(); child.stdout = new EventEmitter(); child.stderr = new EventEmitter(); child.kill = () => {};
    setImmediate(() => { child.stdout.emit("data", "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"); child.emit("close", 0, null); });
    return child;
  };
  const exe = (name) => ({ path: `/t/${name}`, sha256: "ab".repeat(32), package_id: `path+file:///s/crates/${name}#0.1.0`, target: name, kind: "lib" });
  const env = { PATH: "/bin", CARGO_REGISTRY_TOKEN: "x", AZURE_CLIENT_SECRET: "x", MY_PASSWORD: "x", OPENAI_API_KEY: "x", SIGNING_PRIVATE_KEY: "x", github_token: "x", HOME: "/h" };
  const ran = await runTests({ executables: [exe("a"), exe("b")], crates: [{ name: "a", dir: "/s/crates/a" }, { name: "b", dir: "/s/crates/b", assetGated: true }], env, jobs: 1, spawn, hashOf: () => "ab".repeat(32) });
  assert.equal(ran.byCrate.a.result, "passed"); assert.equal(ran.byCrate.b.result, "passed"); assert.equal(seen.length, 2);
  for (const s of seen) {
    for (const name of Object.keys(s.env)) assert.equal(CREDENTIAL_NAME.test(name), false, `${name} reached ${s.file}`);
    assert.equal(s.env.PATH, "/bin"); assert.equal(s.env.HOME, "/h"); assert.equal(s.env.RIGHTKIT_ISOLATED_CHECKOUT, "1"); assert.equal(s.env.CARGO_TERM_COLOR, "never");
  }
  assert.equal(seen.find((s) => s.file === "/t/a").env.RIGHTKIT_REQUIRE_ASSETS, "1");
  assert.equal(seen.find((s) => s.file === "/t/b").env.RIGHTKIT_REQUIRE_ASSETS, "0");
  assert.equal(seen.find((s) => s.file === "/t/a").env.CARGO_MANIFEST_DIR, "/s/crates/a");
  // The per-crate rows use the same function (local-publish.mjs), so the two paths cannot differ again.
  assert.deepEqual(Object.keys(testProgramEnv({ A_TOKEN: "1", B: "2" }, false)).sort(), ["B", "CARGO_TERM_COLOR", "RIGHTKIT_ISOLATED_CHECKOUT", "RIGHTKIT_REQUIRE_ASSETS"]);
  assert.match(fs.readFileSync(new URL("../local-publish.mjs", import.meta.url), "utf8"), /const testEnv = \(deps, isAssetGated\) => testProgramEnv\(/);
});

test("G19: the gate-code hash covers every file the build-together path imports, not only gate/", async () => {
  const { gateCodeFiles } = await import("./compile.mjs");
  const names = gateCodeFiles().map((f) => f.name);
  for (const want of ["compile.mjs", "tests.mjs", "run-calls.mjs", "../seam-broker.mjs", "../gate-seam.mjs", "../test-env.mjs", "../cross-targets.mjs"]) assert.ok(names.includes(want), `${want} is not in the hash`);
  assert.equal(names.some((n) => n.endsWith(".test.mjs")), false);
  // Followed to the end, each file once, in a fixed order; an unreadable import throws.
  const files = { "/g/a.mjs": 'import { b } from "../b.mjs";', "/b.mjs": 'export * from "./c.mjs"; const x = await import("./g/a.mjs");', "/c.mjs": "export const c = 1;" };
  const read = (f) => { const k = f.split(path.sep).join("/").replace(/^[A-Za-z]:/, ""); if (!(k in files)) throw new Error(`no ${k}`); return files[k]; };
  assert.deepEqual(gateCodeFiles(path.resolve("/g"), { readFile: read, list: () => ["a.mjs", "a.test.mjs", "notes.txt"] }).map((f) => f.name), ["../b.mjs", "../c.mjs", "a.mjs"]);
  files["/c.mjs"] = 'import "./gone.mjs";';
  assert.throws(() => gateCodeFiles(path.resolve("/g"), { readFile: read, list: () => ["a.mjs"] }), /no \/gone\.mjs/);
});

test("G17: a test program past its time limit is asked to stop as a tree, is always unreaped, and nothing more starts", async () => {
  const { EventEmitter } = await import("node:events");
  const { stopTree, treeGone } = await import("./tests.mjs");
  const exe = (name) => ({ path: `/t/${name}`, sha256: "ab".repeat(32), package_id: `path+file:///s/crates/${name}#0.1.0`, target: name, kind: "lib" });
  const fake = () => { const started = []; const options = [];
    const spawn = (file, args, opts) => { started.push(file); options.push(opts); const c = new EventEmitter(); c.pid = 4242; c.stdout = new EventEmitter(); c.stderr = new EventEmitter(); c.kill = () => { throw new Error("child.kill must not be the stop"); }; return c; };
    return { spawn, started, options };
  };
  const base = { executables: [exe("a"), exe("b")], crates: [{ name: "a", dir: "/s/crates/a" }, { name: "b", dir: "/s/crates/b" }], env: { PATH: "/bin" }, jobs: 1, hashOf: () => "ab".repeat(32), timeoutMs: 15, reapMs: 60, pollMs: 5 };
  const okStop = () => ({ ok: true, detail: "" });

  // POSIX, the group answers "no such process" after the stop: still unreaped, because a process can leave the group. b never starts.
  const p = fake();
  const proven = await runTests({ ...base, spawn: p.spawn, stop: okStop, gone: () => true, platform: "linux" });
  assert.equal(p.options[0].detached, true); assert.deepEqual(p.started, ["/t/a"]);
  assert.equal(proven.byCrate.a.result, "failed"); assert.match(proven.byCrate.a.detail, /timed out after 0 s; what it started is not proven stopped \(its process group is gone, but a process that left the group cannot be ruled out\)/);
  assert.equal(proven.counts.unreaped, 1); assert.equal(proven.byCrate.b.result, "unknown");

  // The record beside the snapshot lock cannot be written: the program is asked to stop and is unreaped, even when the stop says ok. b never starts.
  const r = fake(); const asked = [];
  const unrecorded = await runTests({ ...base, spawn: r.spawn, stop: (c) => { asked.push(c.pid); return { ok: true, detail: "" }; }, record: () => { throw new Error("the child record cannot be written"); }, platform: "linux" });
  assert.deepEqual(asked, [4242]); assert.deepEqual(r.started, ["/t/a"]); assert.equal(unrecorded.counts.unreaped, 1);
  assert.match(unrecorded.byCrate.a.detail, /the child record cannot be written; it is not proven stopped/); assert.equal(unrecorded.byCrate.b.result, "unknown");

  // POSIX, a surviving descendant: the program itself closed, the group still answers. Not proven: unreaped, and b is never started.
  const d = fake();
  const closing = (file, args, opts) => { const c = d.spawn(file, args, opts); setTimeout(() => c.emit("close", null, "SIGKILL"), 25); return c; };
  const survivor = await runTests({ ...base, spawn: closing, stop: okStop, gone: () => false, platform: "linux" });
  assert.equal(survivor.counts.unreaped, 1); assert.deepEqual(d.started, ["/t/a"]);
  assert.equal(survivor.byCrate.a.result, "failed"); assert.match(survivor.byCrate.a.detail, /not proven stopped \(its process group still answered/);
  assert.equal(survivor.byCrate.b.result, "unknown"); assert.match(survivor.byCrate.b.detail, /not run: an earlier test program is not proven stopped/);

  // Windows, the program ended after a clean taskkill: still no proof for what it started, so unreaped. The child is not detached there.
  const w = fake();
  const wClosing = (file, args, opts) => { const c = w.spawn(file, args, opts); setTimeout(() => c.emit("close", 1, null), 25); return c; };
  const win = await runTests({ ...base, spawn: wClosing, stop: okStop, platform: "win32" });
  assert.equal(w.options[0].detached, undefined); assert.equal(win.counts.unreaped, 1); assert.deepEqual(w.started, ["/t/a"]);
  assert.match(win.byCrate.a.detail, /Windows gives no proof for the processes it started/);

  // A stop request that failed or hung is unreaped at once, with the reason.
  const f = fake();
  const failed = await runTests({ ...base, spawn: f.spawn, stop: () => ({ ok: false, detail: "taskkill did not finish (ETIMEDOUT)" }), gone: () => true, platform: "win32" });
  assert.equal(failed.counts.unreaped, 1); assert.match(failed.byCrate.a.detail, /not proven stopped \(taskkill did not finish \(ETIMEDOUT\)\)/);

  // stopTree: taskkill /T /F with a deadline on Windows, its exit read; the process group elsewhere, its failure read.
  const calls = [];
  assert.deepEqual(stopTree({ pid: 7 }, { platform: "win32", killMs: 1234, run: (...x) => { calls.push(x); return { status: 0 }; } }), { ok: true, detail: "" });
  assert.deepEqual(calls[0].slice(0, 2), ["taskkill", ["/T", "/F", "/PID", "7"]]); assert.equal(calls[0][2].timeout, 1234);
  assert.equal(stopTree({ pid: 7 }, { platform: "win32", run: () => ({ status: 128 }) }).ok, true);
  assert.match(stopTree({ pid: 7 }, { platform: "win32", run: () => ({ status: 1 }) }).detail, /taskkill exited 1/);
  assert.match(stopTree({ pid: 7 }, { platform: "win32", run: () => ({ status: null, error: Object.assign(new Error("x"), { code: "ETIMEDOUT" }) }) }).detail, /did not finish \(ETIMEDOUT\)/);
  const sig = []; assert.equal(stopTree({ pid: 7 }, { platform: "linux", kill: (pid, s) => sig.push([pid, s]) }).ok, true);
  assert.deepEqual(sig, [[-7, "SIGKILL"]]);
  const err = (code) => () => { throw Object.assign(new Error(code), { code }); };
  assert.equal(stopTree({ pid: 7 }, { platform: "linux", kill: err("ESRCH") }).ok, true);
  assert.match(stopTree({ pid: 7 }, { platform: "linux", kill: err("EPERM") }).detail, /could not be signalled \(EPERM\)/);
  // treeGone: only "no such process" says the group is gone; a live group and a refused signal do not; Windows has no answer here.
  assert.equal(treeGone({ pid: 7 }, { platform: "linux", kill: err("ESRCH") }), true);
  assert.equal(treeGone({ pid: 7 }, { platform: "linux", kill: err("EPERM") }), false);
  assert.equal(treeGone({ pid: 7 }, { platform: "linux", kill: () => true }), false);
  assert.equal(treeGone({ pid: 7 }, { platform: "win32" }), null);
});

test("G17: after a test program that is not proven stopped, calls not yet answered are stopped and no crate is called passed", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g17-"));
  try {
    for (const name of ["a", "b"]) { fs.mkdirSync(path.join(dir, "crates", name, "src"), { recursive: true }); fs.writeFileSync(path.join(dir, "crates", name, "Cargo.toml"), `[package]\nname = "${name}"\nversion = "0.1.0"\n`); fs.writeFileSync(path.join(dir, "crates", name, "src", "lib.rs"), ""); }
    const receipt = path.join(dir, "receipt.json"); fs.writeFileSync(receipt, JSON.stringify({ testExecutables: [], environment: { forwarded: [] } }));
    const sent = [];
    const send = (call) => { sent.push(call.stage);
      const lines = []; for (const c of call.crates) for (const t of call.targets ?? [targetsFor().hostTriple]) lines.push(JSON.stringify({ reason: "compiler-artifact", package_id: `path+file:///s/crates/${c.name}#0.1.0`, target: { kind: ["lib"], name: c.name }, filenames: [`/t/${t}/lib${c.name}.rlib`] }));
      lines.push(JSON.stringify({ reason: "build-finished", success: true }));
      return { status: 0, stdout: lines.join("\n"), stderr: "", requestId: "r", receipt, receiptSha256: "x" };
    };
    const unsettled = []; const lines = [];
    const run = await compileTogether({ snapshot: dir, commit: "c".repeat(40), crates: ["a", "b"], client: null, env: {}, verdictFile: path.join(dir, "v.json"), storeDir: null, send, out: (l) => lines.push(l), onUnsettled: (call, why) => unsettled.push(why),
      runTestsWith: async ({ crates }) => ({ byCrate: Object.fromEntries(crates.map((c) => [c.name, { result: c.name === "a" ? "failed" : "unknown", detail: "x", programs: 1, passed: 0, failed: 0, ignored: 0 }])), counts: { programs: 2, ran: 1, cached: 0, unreaped: 1 } }) });
    assert.ok(sent.includes("test-build"), "a test build was sent");
    assert.equal(unsettled.length, 1); assert.match(unsettled[0].reason, /not proven stopped/);
    assert.equal(run.code, 1); assert.equal(run.counts.tests.unreaped, 1);
    assert.equal(run.byCrate.a.result, "failed"); assert.equal(run.byCrate.b.result, "unknown"); assert.match(run.byCrate.b.detail, /stopped after .*not proven stopped; calls not yet answered were stopped/);
    assert.ok(lines.some((l) => /^stopped after /.test(l)));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("G16: a remembered test pass belongs to one commit and gate, one crate and the exact environment the program gets", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g16-"));
  try {
    const { EventEmitter } = await import("node:events");
    const { testKeyEnv } = await import("../test-env.mjs");
    let ran = 0;
    const spawn = () => { ran += 1; const c = new EventEmitter(); c.pid = 1; c.stdout = new EventEmitter(); c.stderr = new EventEmitter(); setImmediate(() => { c.stdout.emit("data", "test result: ok. 1 passed; 0 failed; 0 ignored\n"); c.emit("close", 0, null); }); return c; };
    const exe = { path: "/t/a", sha256: "ab".repeat(32), package_id: "path+file:///s/crates/a#0.1.0", target: "a", kind: "lib" };
    const store = fileStore(dir);
    const go = (over = {}) => runTests({ executables: [exe], crates: [{ name: "a", dir: "/s/crates/a", ...(over.crate ?? {}) }], env: { PATH: "/bin", TEMP: "/tmp/one", ...(over.env ?? {}) }, jobs: 1, hashOf: () => "ab".repeat(32), store, scope: over.scope ?? "commit-1", spawn, record: (c) => c });
    const runs = async (over) => { const before = ran; const r = await go(over); assert.equal(r.byCrate.a.result, "passed"); return ran - before; };
    assert.equal(await runs(), 1, "first run");
    assert.equal(await runs(), 0, "same commit, same environment: remembered");
    // Another commit (same program bytes, a changed fixture or dependency): runs again. So does another gate or broker, through the scope.
    assert.equal(await runs({ scope: "commit-2" }), 1);
    // Same commit, another temp folder: runs again (rightkit-sandbox's tests work under temp_dir()). So does any other variable, and the asset rule.
    assert.equal(await runs({ env: { TEMP: "/tmp/two" } }), 1);
    assert.equal(await runs({ env: { ANYTHING_AT_ALL: "1" } }), 1);
    assert.equal(await runs({ crate: { assetGated: true } }), 1);
    // A credential-named variable never reaches the program, so it is not in the key either.
    assert.equal(await runs({ env: { MY_TOKEN: "x" } }), 0);
    assert.deepEqual(testKeyEnv({ B: "2", A: "1", C: undefined }), [["A", "1"], ["B", "2"]]);
    // A store without a scope is refused: nothing is ever remembered commit-less again.
    await assert.rejects(() => runTests({ executables: [exe], crates: [{ name: "a", dir: "/s/crates/a" }], env: {}, store, spawn }), /a store needs a scope/);
    // The build-together path hands the runner the scope of its own identity.
    assert.match(fs.readFileSync(new URL("./compile.mjs", import.meta.url), "utf8"), /runTestsWith\(\{ executables, crates: green, env, store, scope: callScope\(o\.call\) \}\)/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("G18: a remembered call carries the variables the broker forwards to Cargo, and is remembered only when the receipt shows nothing else was forwarded", async () => {
  const { CALL_KEY_ENV, CALL_DISPLAY_ENV, forwardedOf, unrememberable } = await import("./run-calls.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g18-"));
  try {
    const identity = { commit: "c".repeat(40), toolchain: "t", host: "win32", broker: "b", gate: "g" };
    const call = { id: "lint:default:win32", stage: "lint", round: "default", crates: [{ name: "a", targets: ["x86_64-pc-windows-msvc"] }], args: ["clippy", "-p", "a"] };
    // The key: a result-relevant forwarded variable changes it; a display-only one, and one the broker never forwards, do not.
    const content = SAME();
    const base = callKey(call, identity, { TZ: "UTC", TERM: "xterm", PATH: "/bin" }, content);
    assert.equal(callKey(call, identity, { TZ: "UTC", TERM: "dumb", NO_COLOR: "1", PATH: "/elsewhere", WT_SESSION: "x" }, content), base);
    for (const name of CALL_KEY_ENV) assert.notEqual(callKey(call, identity, { TZ: "UTC", [name]: "changed" }, content), base, name);
    assert.notEqual(callKey(call, identity, {}, content), base, "an unset variable is not the same as a set one");
    assert.deepEqual([...CALL_KEY_ENV].sort(), ["ANDROID_NDK_HOME", "CI", "IPHONEOS_DEPLOYMENT_TARGET", "NDK_HOME", "RUSTDOCFLAGS", "RUST_BACKTRACE", "RUST_LOG", "SOURCE_DATE_EPOCH", "TZ"]);
    assert.deepEqual([...CALL_DISPLAY_ENV].sort(), ["CARGO_TERM_COLOR", "NO_COLOR", "TERM", "__CF_USER_TEXT_ENCODING"]);

    // What may be remembered.
    assert.equal(unrememberable([]), null); assert.equal(unrememberable(["TZ", "TERM", "CI"]), null);
    assert.match(unrememberable(["TZ", "CC_aarch64-linux-android"]), /the broker forwarded CC_aarch64-linux-android, which the remembered-call key does not carry/);
    assert.match(unrememberable(null), /does not say which environment variables the broker forwarded/);
    // forwardedOf reads the signed receipt; a missing file, a receipt without the field or a malformed list is "does not say".
    const receipt = (name, body) => { const f = path.join(dir, name); fs.writeFileSync(f, JSON.stringify(body)); return f; };
    assert.deepEqual(forwardedOf({ receipt: receipt("ok.json", { environment: { digest: "d", forwarded: ["TZ"], dropped: ["PATH"] } }) }), ["TZ"]);
    assert.equal(forwardedOf({ receipt: receipt("old.json", { id: "x" }) }), null);
    assert.equal(forwardedOf({ receipt: receipt("bad.json", { environment: { forwarded: [1] } }) }), null);
    assert.equal(forwardedOf({ receipt: path.join(dir, "missing.json") }), null); assert.equal(forwardedOf({ receipt: null }), null);

    // End to end through runCalls with real receipts on disk.
    const lines = (c) => [...c.crates.map((x) => JSON.stringify({ reason: "compiler-artifact", package_id: `path+file:///s/crates/${x.name}#0.1.0`, target: { kind: ["lib"], name: x.name }, filenames: [`/t/x86_64-pc-windows-msvc/lib${x.name}.rlib`] })), JSON.stringify({ reason: "build-finished", success: true })].join("\n");
    const sender = (file) => { let sent = 0; return { send: (c) => { sent += 1; return { status: 0, stdout: lines(c), stderr: "", requestId: "r", receipt: file, receiptSha256: "x" }; }, sent: () => sent }; };
    const go = (s, env, storeDir) => runCalls({ signedBroker: (job, id) => id.broker, calls: [call], send: s.send, store: fileStore(storeDir), identity, hostTriple: "x86_64-pc-windows-msvc", env, contentOf: SAME });
    // Remembered: same environment again sends nothing; a changed TZ sends it again; a changed TERM does not.
    const a = sender(receipt("a.json", { environment: { forwarded: ["TZ", "TERM"] } })); const sa = path.join(dir, "sa");
    assert.equal(go(a, { TZ: "UTC", TERM: "xterm" }, sa).counts.notRemembered, 0);
    assert.equal(go(a, { TZ: "UTC", TERM: "dumb" }, sa).counts.skipped, 1); assert.equal(a.sent(), 1);
    assert.equal(go(a, { TZ: "Asia/Bangkok", TERM: "xterm" }, sa).counts.ran, 1); assert.equal(a.sent(), 2);
    // Not remembered: the broker forwarded a name the key does not carry, or the receipt does not say. The crate still passes; the next run sends the call again.
    for (const [name, body, why] of [["ndk.json", { environment: { forwarded: ["ANDROID_NDK_HOME", "AR_aarch64-linux-android"] } }, /forwarded AR_aarch64-linux-android/], ["none.json", { id: "x" }, /does not say/]]) {
      const b = sender(receipt(name, body)); const sb = path.join(dir, `s-${name}`);
      const first = go(b, { TZ: "UTC" }, sb);
      assert.equal(first.outcomes[0].results[0].result, "passed"); assert.match(first.outcomes[0].notRemembered, why); assert.equal(first.counts.notRemembered, 1);
      assert.equal(go(b, { TZ: "UTC" }, sb).counts.skipped, 0); assert.equal(b.sent(), 2);
    }
    // The build-together path sends the environment it really uses.
    assert.match(fs.readFileSync(new URL("./compile.mjs", import.meta.url), "utf8"), /store: callStore, identity, hostTriple, env: \(c\) => callEnv\(seamEnv, c\),/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("G22: a docs call denies rustdoc warnings as CI does, and a pass made without the flag is never reused for a call sent with it", async () => {
  const { callEnv } = await import("./compile.mjs");
  const { DOC_DENY } = await import("./calls.mjs");
  const { DOC_RUSTDOCFLAGS } = await import("../deterministic-scans.mjs");
  const { unrememberable } = await import("./run-calls.mjs");
  assert.equal(DOC_DENY, DOC_RUSTDOCFLAGS); assert.equal(DOC_DENY, "-D warnings");
  // The environment of each call: docs carry the pinned value whatever the session had; no other call carries the variable.
  assert.equal(callEnv({ PATH: "/bin" }, { stage: "docs" }).RUSTDOCFLAGS, "-D warnings");
  assert.equal(callEnv({ PATH: "/bin", RUSTDOCFLAGS: "--cfg x" }, { stage: "docs" }).RUSTDOCFLAGS, "-D warnings");
  for (const stage of ["lint", "test-build"]) assert.equal(Object.hasOwn(callEnv({ RUSTDOCFLAGS: "-D warnings", PATH: "/bin" }, { stage }), "RUSTDOCFLAGS"), false);
  assert.equal(callEnv({ PATH: "/bin" }, { stage: "docs" }).PATH, "/bin");
  // A receipt that lists RUSTDOCFLAGS as forwarded is still rememberable.
  assert.equal(unrememberable(["RUSTDOCFLAGS"]), null);

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g22-"));
  try {
    const identity = { commit: "c".repeat(40), toolchain: "t", host: "win32", broker: "b", gate: "g" };
    const call = { id: "docs:default", stage: "docs", round: "default", crates: [{ name: "a", targets: ["x86_64-pc-windows-msvc"] }], args: ["doc", "-p", "a"] };
    assert.notEqual(callKey(call, identity, {}, SAME()), callKey(call, identity, { RUSTDOCFLAGS: "-D warnings" }, SAME()), "absent and present are different keys");
    const receipt = path.join(dir, "r.json"); fs.writeFileSync(receipt, JSON.stringify({ environment: { forwarded: ["RUSTDOCFLAGS"] } }));
    const seen = [];
    const send = (c) => { seen.push(c.id); return { status: 0, stdout: [JSON.stringify({ reason: "compiler-artifact", package_id: "path+file:///s/crates/a#0.1.0", target: { kind: ["lib"], name: "a" }, filenames: ["/t/x86_64-pc-windows-msvc/liba.rlib"] }), JSON.stringify({ reason: "build-finished", success: true })].join("\n"), stderr: "", requestId: "r", receipt, receiptSha256: "x" }; };
    const store = fileStore(path.join(dir, "store"));
    const go = (env) => runCalls({ signedBroker: (job, id) => id.broker, calls: [call], send, store, identity, hostTriple: "x86_64-pc-windows-msvc", env, contentOf: SAME });
    // A pass remembered from a run that sent no flag (the gate before this change)...
    assert.equal(go({}).counts.ran, 1);
    assert.equal(go({}).counts.skipped, 1);
    // ...is not a hit for the call sent with the flag: it is decided before the store is looked up, per call.
    assert.equal(go((c) => callEnv({}, c)).counts.ran, 1); assert.equal(seen.length, 2);
    assert.equal(go((c) => callEnv({}, c)).counts.skipped, 1); assert.equal(seen.length, 2);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
  // The build-together path sends and keys every call with callEnv; the per-crate doc row carries the same flag in its own environment.
  const compile = fs.readFileSync(new URL("./compile.mjs", import.meta.url), "utf8");
  assert.match(compile, /env: callEnv\(seamEnv, call\), client/); assert.match(compile, /env: \(c\) => callEnv\(seamEnv, c\),/);
  assert.match(fs.readFileSync(new URL("../deterministic-scans.mjs", import.meta.url), "utf8"), /id: rustScanId\.doc\(name\), class: B, batchUnit: name, \.\.\.scan, env: \{ \.\.\.\(scan\.env \?\? \{\}\), RUSTDOCFLAGS: DOC_RUSTDOCFLAGS \} \}/);
});

test("G7: when the broker dropped part of a job's output, crates are judged from the job log only when the receipt shows the log is whole and its records are intact", async () => {
  const { fullOutputOf } = await import("./run-calls.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g7-"));
  try {
    const identity = { commit: "c".repeat(40), toolchain: "t", host: "win32", broker: "b", gate: "g" };
    const T = "x86_64-pc-windows-msvc";
    const call = { id: "lint:default:win32", stage: "lint", round: "default", crates: ["a", "b", "c"].map((name) => ({ name, targets: [T] })), args: ["clippy", "-p", "a", "-p", "b", "-p", "c"] };
    const art = (n) => JSON.stringify({ reason: "compiler-artifact", package_id: `path+file:///s/crates/${n}#0.1.0`, target: { kind: ["lib"], name: n }, filenames: [`/t/${T}/lib${n}.rlib`] });
    const err = (n) => JSON.stringify({ reason: "compiler-message", package_id: `path+file:///s/crates/${n}#0.1.0`, message: { level: "error", rendered: `error in ${n}` } });
    const done = (ok) => JSON.stringify({ reason: "build-finished", success: ok });
    const whole = [art("a"), "   Compiling b v0.1.0 (stderr text between records is fine)", art("b"), art("c"), done(true)].join("\n");
    const partial = [art("a"), done(true)].join("\n"); // the middle (b and c) was dropped from the stream
    const size = Buffer.byteLength(whole);
    const logFile = (name, text) => { const f = path.join(dir, name); fs.writeFileSync(f, text); return f; };
    const receipt = (name, body) => { const f = path.join(dir, name); fs.writeFileSync(f, JSON.stringify({ environment: { forwarded: [] }, ...body })); return f; };
    const good = (over = {}, logOver = {}) => ({ outputDroppedBytes: 5000, diagnosticsPath: logFile("job.log", whole), output: { bytes: size, log: { bytes: size, truncated: false, ...logOver } }, ...over });
    const run = (file, stdout, status = 0) => runCalls({ signedBroker: (job, id) => id.broker, calls: [call], send: () => ({ status, stdout, stderr: "", requestId: "r", receipt: file, receiptSha256: "x" }), store: null, identity, hostTriple: T });
    const words = (r) => Object.fromEntries(r.outcomes[0].results.map((x) => [x.crate, x.result]));

    // Nothing dropped: no log is read; the stream is judged as it is.
    assert.deepEqual(fullOutputOf({ receipt: receipt("none.json", good({ outputDroppedBytes: 0 })) }), { dropped: 0, full: null, why: null });
    assert.deepEqual(words(run(path.join(dir, "none.json"), partial)), { a: "passed", b: "not-built", c: "not-built" });
    // Dropped, and the receipt shows the log is whole: all three passed, from the log. Late output appended after the counted bytes is not read.
    assert.deepEqual(fullOutputOf({ receipt: receipt("log.json", good()) }), { dropped: 5000, full: whole, why: null });
    assert.deepEqual(words(run(path.join(dir, "log.json"), partial)), { a: "passed", b: "passed", c: "passed" });
    assert.equal(fullOutputOf({ receipt: receipt("late.json", good({ diagnosticsPath: logFile("late.log", `${whole}\n${err("a")}\n`) })) }).full, whole);

    // Every way the log cannot stand in for the output: each one a named reason and no text.
    const refused = [
      ["no log named", good({ diagnosticsPath: null }), /names no job log/],
      ["no log record", { outputDroppedBytes: 5000, diagnosticsPath: logFile("job.log", whole), output: { bytes: size } }, /names no job log/],
      ["log capped", good({}, { truncated: true }), /cut at its size limit/],
      ["truncated not stated", good({}, { truncated: undefined }), /cut at its size limit/],
      ["bytes differ", good({}, { bytes: size - 1 }), /does not hold every byte/],
      ["swept", good({ diagnosticsPath: path.join(dir, "gone.log") }), /cannot be read/],
      ["short file", good({ diagnosticsPath: logFile("short.log", whole.slice(0, 20)) }), /shorter than the receipt says/],
    ];
    for (const [label, body, why] of refused) { const o = fullOutputOf({ receipt: receipt(`${label.replace(/ /g, "-")}.json`, body) }); assert.equal(o.full, null, label); assert.match(o.why, why, label); assert.equal(o.dropped, 5000, label); }
    // The log mixes both streams: stderr text written into a record makes the log unusable; it is not repaired.
    const cut = art("b"); const mixed = [art("a"), `${cut.slice(0, 40)}warning: unused variable\n${cut.slice(40)}`, art("c"), done(true)].join("\n");
    const m = fullOutputOf({ receipt: receipt("mixed.json", { outputDroppedBytes: 5000, diagnosticsPath: logFile("mixed.log", mixed), output: { bytes: Buffer.byteLength(mixed), log: { bytes: Buffer.byteLength(mixed), truncated: false } } }) });
    assert.equal(m.full, null); assert.match(m.why, /other output written into one of Cargo's records/);
    const glued = [art("a"), `warning: no newline${art("b")}`, done(true)].join("\n");
    assert.equal(fullOutputOf({ receipt: receipt("glued.json", { outputDroppedBytes: 5000, diagnosticsPath: logFile("glued.log", glued), output: { bytes: Buffer.byteLength(glued), log: { bytes: Buffer.byteLength(glued), truncated: false } } }) }).full, null);

    // A broker that keeps the build's own output stream alone (output.stdout): that log is used, and the mixed one is not consulted.
    const so = (over = {}, logOver = {}) => ({ outputDroppedBytes: 5000, diagnosticsPath: logFile("mixed2.log", mixed), output: { bytes: 99999, log: { bytes: 1, truncated: true }, stdout: { bytes: size, log: { path: logFile("job.stdout.log", `${whole}\n${err("a")}`), bytes: size, truncated: false, ...logOver }, ...over } } });
    assert.deepEqual(fullOutputOf({ receipt: receipt("so.json", so()) }), { dropped: 5000, full: whole, why: null });
    assert.deepEqual(words(run(path.join(dir, "so.json"), partial)), { a: "passed", b: "passed", c: "passed" });
    // Present but not whole: unknown. It never falls back to the mixed log, even a usable one.
    const fallback = { outputDroppedBytes: 5000, diagnosticsPath: logFile("job.log", whole) };
    for (const [label, body, why] of [
      ["so no log", { ...fallback, output: { bytes: size, log: { bytes: size, truncated: false }, stdout: { bytes: size } } }, /kept no log of the build's own output stream/],
      ["so cut", so({}, { truncated: true }), /own output stream was cut/],
      ["so bytes", so({ bytes: size + 1 }), /does not hold every byte of it/],
      ["so gone", so({}, { path: path.join(dir, "gone.stdout.log") }), /own output stream cannot be read/],
      ["so short", so({}, { path: logFile("short.stdout.log", whole.slice(0, 10)) }), /shorter on disk/],
    ]) { const o = fullOutputOf({ receipt: receipt(`${label.replace(/ /g, "-")}.json`, body) }); assert.equal(o.full, null, label); assert.match(o.why, why, label); }

    // Without a usable log: nothing is passed or called not built from the partial stream; an error that was seen still fails; no green rerun.
    const blind = run(path.join(dir, "mixed.json"), [art("a"), err("b"), done(false)].join("\n"), 101);
    assert.deepEqual(words(blind), { a: "unknown", b: "failed", c: "unknown" });
    assert.match(blind.outcomes[0].results[0].detail, /dropped 5000 bytes of this job's output and its log cannot stand in for it \(the job log has other output written into one of Cargo's records/);
    assert.equal(blind.counts.greenReruns, 0, "no green rerun is built on a partial stream");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("a test program that exited 0 is not passed when what it printed contradicts that; zero tests and a custom harness still qualify", async () => {
  const { libtestProblem } = await import("./tests.mjs");
  const ok = "running 3 tests\ntest a ... ok\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n";
  assert.equal(libtestProblem(ok), null);
  assert.equal(libtestProblem("running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured\n"), null, "a real zero-test run");
  assert.equal(libtestProblem("custom harness: all good\n"), null, "a harness that prints no libtest lines is judged by its exit code");
  assert.equal(libtestProblem(""), null);
  // The header survived and the summary did not: the run did not finish reporting.
  assert.match(libtestProblem("running 12 tests\ntest a ... ok\n"), /1 test run\(s\) started and 0 reported a result/);
  assert.match(libtestProblem(`${ok}running 5 tests\ntest b ... ok\n`), /2 test run\(s\) started and 1 reported a result/);
  // A summary line that cannot be read is not taken as zero.
  assert.match(libtestProblem("running 3 tests\ntest result: ok. 3 pas"), /could not be read/);
  assert.match(libtestProblem("test result: weird\n"), /could not be read/);
  // The summary itself says tests failed.
  assert.match(libtestProblem("running 2 tests\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n"), /reports 1 failed test\(s\) \(FAILED\) although it exited 0/);
  assert.match(libtestProblem("running 2 tests\ntest result: ok. 1 passed; 1 failed; 0 ignored\n"), /reports 1 failed/);
  // A head cut off by the kept-tail limit (no header, summary present) is fine.
  assert.equal(libtestProblem("test z ... ok\ntest result: ok. 900 passed; 0 failed; 0 ignored\n"), null);

  // Through the runner: such a program fails its crate, and is not remembered; a clean one is.
  const { EventEmitter } = await import("node:events");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-sum-"));
  try {
    const exe = (name) => ({ path: `/t/${name}`, sha256: "ab".repeat(32), package_id: `path+file:///s/crates/${name}#0.1.0`, target: name, kind: "lib" });
    const printed = { cut: "running 12 tests\ntest a ... ok\n", lying: "running 2 tests\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n", fine: ok, harness: "done\n" };
    let ran = 0;
    const spawn = (file) => { ran += 1; const c = new EventEmitter(); c.pid = 1; c.stdout = new EventEmitter(); c.stderr = new EventEmitter(); setImmediate(() => { c.stdout.emit("data", printed[path.posix.basename(file)]); c.emit("close", 0, null); }); return c; };
    const names = ["cut", "lying", "fine", "harness"];
    const go = () => runTests({ executables: names.map(exe), crates: names.map((name) => ({ name, dir: "/s" })), env: {}, jobs: 1, hashOf: () => "ab".repeat(32), store: fileStore(dir), scope: "s", spawn, record: (c) => c });
    const first = await go();
    assert.deepEqual(Object.fromEntries(names.map((n) => [n, first.byCrate[n].result])), { cut: "failed", lying: "failed", fine: "passed", harness: "passed" });
    assert.match(first.byCrate.cut.detail, /exited 0 but 1 test run\(s\) started and 0 reported a result/);
    assert.match(first.byCrate.lying.detail, /exited 0 but its summary reports 1 failed/);
    assert.equal(first.byCrate.lying.failed, 1, "the reported failures are counted, not zeroed");
    const before = ran; const second = await go();
    assert.equal(ran - before, 2, "only the two contradicted programs run again; the clean ones were remembered");
    assert.equal(second.byCrate.cut.result, "failed"); assert.equal(second.counts.cached, 2);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("a test program's summary is counted over its whole output, whatever follows it and however it is chunked", async () => {
  const { libtestScanner, libtestProblem, libtestSummary } = await import("./tests.mjs");
  const feed = (text, size) => { const sc = libtestScanner(); for (let i = 0; i < text.length; i += size) sc.push(text.slice(i, i + size)); return sc.stats(); };
  const noise = "note: trailing diagnostic line that says nothing\n".repeat(900); // about 44 KB, more than the 20 KB kept for reading
  // An ignored count, then far more than the kept tail of other output: still counted.
  const ignored = `running 5 tests\ntest result: ok. 4 passed; 0 failed; 1 ignored; 0 measured\n${noise}`;
  for (const size of [1, 7, 4096, ignored.length]) assert.deepEqual(libtestSummary(feed(ignored, size)), { passed: 4, failed: 0, ignored: 1, lines: 1 }, `chunk ${size}`);
  // A failure, a run that never reported, and an unreadable summary, each followed by the same trailing output.
  assert.match(libtestProblem(feed(`running 2 tests\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n${noise}`, 4096)), /reports 1 failed/);
  assert.match(libtestProblem(feed(`running 9 tests\ntest a ... ok\n${noise}`, 4096)), /1 test run\(s\) started and 0 reported a result/);
  assert.match(libtestProblem(feed(`running 3 tests\ntest result: garbled\n${noise}`, 4096)), /could not be read/);
  // A summary split across chunks at every position reads the same; a last line with no line end is still read.
  const tail = "running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored";
  for (let cut = 1; cut < tail.length; cut += 1) { const sc = libtestScanner(); sc.push(tail.slice(0, cut)); sc.push(tail.slice(cut)); assert.equal(libtestProblem(sc.stats()), null, `cut ${cut}`); }
  // A very long line with no end does not hide what follows it.
  assert.deepEqual(libtestSummary(feed(`${"x".repeat(50000)}\ntest result: ok. 2 passed; 0 failed; 0 ignored\n`, 1000)), { passed: 2, failed: 0, ignored: 0, lines: 1 });
  // Still legitimate: zero tests, and a harness that prints no such lines.
  assert.equal(libtestProblem(feed(`running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored\n${noise}`, 4096)), null);
  assert.equal(libtestProblem(feed(noise, 4096)), null); assert.equal(libtestSummary(feed(noise, 4096)), null);

  // Through the runner, with real chunks: a crate whose program printed an ignored test and then 44 KB more is blocked, and nothing is remembered.
  const { EventEmitter } = await import("node:events");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scan-"));
  try {
    const exe = { path: "/t/a", sha256: "ab".repeat(32), package_id: "path+file:///s/crates/a#0.1.0", target: "a", kind: "lib" };
    let ran = 0;
    const spawn = () => { ran += 1; const c = new EventEmitter(); c.pid = 1; c.stdout = new EventEmitter(); c.stderr = new EventEmitter(); setImmediate(() => { for (let i = 0; i < ignored.length; i += 3000) c.stdout.emit("data", ignored.slice(i, i + 3000)); c.emit("close", 0, null); }); return c; };
    const go = () => runTests({ executables: [exe], crates: [{ name: "a", dir: "/s" }], env: {}, jobs: 1, hashOf: () => "ab".repeat(32), store: fileStore(dir), scope: "s", spawn, record: (c) => c });
    const first = await go();
    assert.equal(first.byCrate.a.result, "failed"); assert.equal(first.byCrate.a.ignored, 1); assert.match(first.byCrate.a.detail, /1 test\(s\) ignored/);
    const named = await runTests({ executables: [exe], crates: [{ name: "a", dir: "/s", allowIgnored: true }], env: {}, jobs: 1, hashOf: () => "ab".repeat(32), spawn, record: (c) => c });
    assert.equal(named.byCrate.a.result, "passed"); assert.equal(named.byCrate.a.ignored, 1);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("test programs at once on the build-together path: cores minus 2, the same rule as the per-crate rows, and never more at a time", async () => {
  const { testProgramsAtOnce } = await import("./tests.mjs");
  const { testRunConcurrency } = await import("../deterministic-scans.mjs");
  for (const cpus of [1, 2, 3, 8, 20, 64]) assert.equal(testProgramsAtOnce({ cpus }), testRunConcurrency({ cpus }), `cpus ${cpus}`);
  assert.equal(testProgramsAtOnce({ cpus: 20 }), 18); assert.equal(testProgramsAtOnce({ cpus: 1 }), 1);
  assert.equal(testProgramsAtOnce(), testRunConcurrency());
  // The runner holds to the width it is given: with jobs 3 and 12 programs, never more than 3 are running.
  const { EventEmitter } = await import("node:events");
  let running = 0; let peak = 0;
  const spawn = () => { running += 1; peak = Math.max(peak, running); const c = new EventEmitter(); c.pid = 1; c.stdout = new EventEmitter(); c.stderr = new EventEmitter(); setTimeout(() => { running -= 1; c.emit("close", 0, null); }, 5); return c; };
  const names = Array.from({ length: 12 }, (_, i) => `c${i}`);
  const r = await runTests({ executables: names.map((n) => ({ path: `/t/${n}`, sha256: "ab".repeat(32), package_id: `path+file:///s/crates/${n}#0.1.0`, target: n })), crates: names.map((name) => ({ name, dir: "/s" })), env: {}, jobs: 3, cpus: 20, hashOf: () => "ab".repeat(32), spawn, record: (c) => c });
  assert.equal(peak, 3); assert.equal(r.counts.ran, 12);
  assert.match(fs.readFileSync(new URL("./tests.mjs", import.meta.url), "utf8"), /jobs = testProgramsAtOnce\(\{ cpus \}\),/);
});

test("a remembered call is filed under the broker's exact build, only when the job's signed receipt names that build, and never when the build is unknown", async () => {
  const { gateIdentity } = await import("./compile.mjs");
  const { signedBrokerOf } = await import("./run-calls.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-bk-"));
  try {
    // The identity: the digest of the runtime manifest beside the client; a version label, a missing or unreadable manifest, or no client is "not known".
    const client = path.join(dir, "rt", "rustright"); fs.mkdirSync(path.dirname(client), { recursive: true });
    const manifest = (m) => fs.writeFileSync(path.join(dir, "rt", "runtime-manifest.json"), JSON.stringify(m));
    const id = (c = client) => gateIdentity({ commit: "c".repeat(40), snapshot: dir, platform: process.platform, client: c });
    const d1 = "1".repeat(64);
    manifest({ version: "rustright-18c1f534", brokerDigest: d1 }); assert.equal(id().broker, d1); assert.equal(id().brokerKnown, true);
    manifest({ version: "rustright-18c1f534" }); assert.equal(id().broker, "unknown"); assert.equal(id().brokerKnown, false);
    manifest({ version: "rustright-18c1f534", brokerDigest: "short" }); assert.equal(id().brokerKnown, false);
    fs.rmSync(path.join(dir, "rt", "runtime-manifest.json")); assert.equal(id().brokerKnown, false);
    assert.equal(id(null).broker, "none"); assert.equal(id(null).brokerKnown, false);
    // Two builds that share a version label no longer share a key.
    manifest({ version: "same-label", brokerDigest: d1 }); const a = id().broker; manifest({ version: "same-label", brokerDigest: "2".repeat(64) }); assert.notEqual(id().broker, a);

    // signedBrokerOf reads the signed part of the job's receipt.
    const receipt = (name, body) => { const f = path.join(dir, name); fs.writeFileSync(f, JSON.stringify({ environment: { forwarded: [] }, ...body })); return f; };
    const by = (digest) => ({ provenance: { payload: { broker: { brokerDigest: digest } } } });
    assert.equal(signedBrokerOf({ receipt: receipt("a.json", by(d1)) }), d1); assert.equal(signedBrokerOf({ receipt: receipt("b.json", {}) }), null); assert.equal(signedBrokerOf({ receipt: path.join(dir, "gone.json") }), null);

    // Remembering: the receipt's broker must be the key's broker.
    const identity = { commit: "c".repeat(40), toolchain: "t", host: "win32", broker: d1, gate: "g" };
    const T = "x86_64-pc-windows-msvc";
    const call = { id: "lint:default:win32", stage: "lint", round: "default", crates: [{ name: "a", targets: [T] }], args: ["clippy", "-p", "a"] };
    const out = [JSON.stringify({ reason: "compiler-artifact", package_id: "path+file:///s/crates/a#0.1.0", target: { kind: ["lib"], name: "a" }, filenames: [`/t/${T}/liba.rlib`] }), JSON.stringify({ reason: "build-finished", success: true })].join("\n");
    const go = (file, storeDir) => runCalls({ calls: [call], send: () => ({ status: 0, stdout: out, stderr: "", requestId: "r", receipt: file, receiptSha256: "x" }), store: fileStore(storeDir), identity, hostTriple: T, contentOf: SAME });
    const same = path.join(dir, "s1"); assert.equal(go(receipt("same.json", by(d1)), same).counts.notRemembered, 0); assert.equal(go(receipt("same.json", by(d1)), same).counts.skipped, 1);
    for (const [name, body, why] of [["other.json", by("9".repeat(64)), /its receipt says broker 9{64} ran it, the key names 1{64}/], ["silent.json", {}, /its receipt says broker \(not stated\) ran it/]]) {
      const sdir = path.join(dir, `s-${name}`); const first = go(receipt(name, body), sdir);
      assert.equal(first.outcomes[0].results[0].result, "passed"); assert.match(first.outcomes[0].notRemembered, why); assert.equal(go(receipt(name, body), sdir).counts.skipped, 0);
    }
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
  // The build-together path keeps no store when the broker's build is unknown, and says so.
  const src = fs.readFileSync(new URL("./compile.mjs", import.meta.url), "utf8");
  assert.match(src, /let store = storeOff \? null : fileStore\(storeDir\);/);
});

test("G30: the running broker is asked once per run before any lookup; unknown, different, or changed during the run means no reuse and no storing", async () => {
  const { runningBrokerDigest } = await import("./compile.mjs");
  const d = "f".repeat(64);
  // The read path: the client's read-only health command, judged from its JSON, never from its exit code.
  const doctor = (answering) => JSON.stringify({ healthy: false, runtime: { expectedBrokerDigest: d }, answeringBroker: answering });
  const run = (stdout, status = 1) => { const seen = []; const out = runningBrokerDigest({ client: "/c/rustright", env: { X: "1" }, spawnSync: (f, a, o) => { seen.push([f, a, o.env]); return { status, stdout }; } }); return { out, seen }; };
  const ok = run(doctor({ answered: true, handshakeRuntime: { brokerDigest: d } }));
  assert.equal(ok.out, d); assert.deepEqual(ok.seen[0].slice(0, 2), ["/c/rustright", ["doctor", "--json", "--no-scan"]]); assert.deepEqual(ok.seen[0][2], { X: "1" });
  assert.equal(run(doctor({ answered: false, handshakeRuntime: { brokerDigest: d } })).out, null);
  assert.equal(run(doctor({ answered: true, handshakeRuntime: {} })).out, null);
  assert.equal(run(JSON.stringify({ runtime: { expectedBrokerDigest: d } }), 0).out, null, "what is on disk is not what is running");
  assert.equal(run("not json", 0).out, null);
  assert.equal(runningBrokerDigest({ client: null, env: {} }), null);
  assert.equal(runningBrokerDigest({ client: "/c/x", env: {}, spawnSync: () => { throw new Error("EACCES"); } }), null);
  assert.equal(runningBrokerDigest({ client: "/c/x", env: {}, spawnSync: () => ({ error: new Error("timeout") }) }), null);

  // Through the build-together run: asked exactly once, before the first call; a matching answer reuses, anything else does not.
  const snap = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g30-"));
  try {
    for (const name of ["a"]) { fs.mkdirSync(path.join(snap, "crates", name, "src"), { recursive: true }); fs.writeFileSync(path.join(snap, "crates", name, "Cargo.toml"), `[package]\nname = "${name}"\nversion = "0.1.0"\n`); fs.writeFileSync(path.join(snap, "crates", name, "src", "lib.rs"), ""); }
    const T = targetsFor("win32", "x64").hostTriple;
    const mk = (signedBy) => { let sent = 0; let asked = 0; const order = [];
      const send = (call) => { sent += 1; order.push("send"); const file = path.join(snap, `r-${sent}-${Math.random()}.json`);
        fs.writeFileSync(file, JSON.stringify({ id: `job-${sent}`, testExecutables: [], environment: { forwarded: call.stage === "docs" ? ["RUSTDOCFLAGS"] : [] }, provenance: { payload: { broker: { brokerDigest: typeof signedBy === "function" ? signedBy(sent) : signedBy } } } }));
        const lines = []; for (const c of call.crates) for (const t of c.targets) lines.push(JSON.stringify({ reason: "compiler-artifact", package_id: `path+file:///s/crates/${c.name}#0.1.0`, target: { kind: ["lib"], name: c.name }, filenames: [`/t/${t}/lib${c.name}.rlib`] }));
        lines.push(JSON.stringify({ reason: "build-finished", success: true }));
        return { status: 0, stdout: lines.join("\n"), stderr: "", requestId: `job-${sent}`, receipt: file, receiptSha256: "x" }; };
      return { send, sent: () => sent, asked: () => asked, order, ask: (answer) => () => { asked += 1; order.push("ask"); return answer; } }; };
    const go = (m, answer, storeName, lines = []) => compileTogether({ snapshot: snap, commit: "c".repeat(40), crates: ["a"], platform: "win32", arch: "x64", client: null, env: {}, verdictFile: path.join(snap, "v.json"), storeDir: path.join(snap, storeName), send: m.send, identityOf: testIdentity, askBroker: m.ask(answer), out: (l) => lines.push(l), runTestsWith: async ({ crates }) => ({ byCrate: Object.fromEntries(crates.map((c) => [c.name, { result: "passed", detail: "", programs: 0, passed: 0, failed: 0, ignored: 0 }])), counts: { programs: 0, ran: 0, cached: 0, unreaped: 0 } }) });
    // The running broker is the installed one: first run sends, second run reuses everything; asked once each time and before the first send.
    const a = mk(TEST_BROKER); const first = await go(a, TEST_BROKER, "s-ok"); const n = a.sent(); assert.ok(n > 0); assert.equal(first.code, 0);
    assert.equal(a.asked(), 1); assert.equal(a.order[0], "ask");
    await go(a, TEST_BROKER, "s-ok"); assert.equal(a.sent(), n, "reused"); assert.equal(a.asked(), 2);
    // Another broker is answering, or none states its build: every call is sent again and nothing is stored, even though passes are on disk.
    for (const [answer, why] of [["9".repeat(64), /the running broker is 9{64}, the installed runtime is f{64}/], [null, /the running broker did not state its build/]]) {
      const lines = []; const b = mk(TEST_BROKER); b.send; await go({ ...b, send: a.send, ask: b.ask }, answer, "s-ok", lines);
      assert.equal(a.sent(), n * (answer ? 2 : 3), "sent again"); assert.ok(lines.some((l) => why.test(l)), lines.join(" | "));
    }
    // The broker changes during the run: the first job is signed by another build. Nothing is filed, and nothing further is looked up or stored.
    const c = mk((i) => (i === 1 ? "9".repeat(64) : TEST_BROKER)); const lines = []; await go(c, TEST_BROKER, "s-changed", lines); const sentOnce = c.sent();
    assert.ok(lines.some((l) => /the broker's build changed during this run/.test(l)), lines.join(" | "));
    await go(c, TEST_BROKER, "s-changed"); assert.equal(c.sent(), sentOnce * 2, "nothing of the changed run was remembered");
  } finally { fs.rmSync(snap, { recursive: true, force: true }); }
});

test("a win32 .cmd broker client is resolved to its shim's .exe before identity, broker probe and dispatch; a bad shim sends nothing", async () => {
  const snap = fakeSnapshot({ a: {} });
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gate-shim-"));
  try {
    const exe = "C:\\runtime\\rustright.exe";
    const shim = path.join(dir, "rustright.cmd");
    fs.writeFileSync(shim, ["@echo off", "rem rustright.build-control.agent-shims.install.v1", "setlocal", 'set "RUSTRIGHT_MANAGED_AGENT_SHIM="', 'set "RIGHTKIT_MANAGED_AGENT_SHIM="', `"${exe}" %*`, "exit /b %ERRORLEVEL%"].join("\r\n"));
    const seen = {};
    const run = await compileTogether({ snapshot: snap, commit: "c".repeat(40), crates: ["a"], platform: "win32", arch: "x64", client: shim, env: {}, verdictFile: path.join(snap, "v.json"), storeDir: path.join(snap, ".calls"), send: fakeSeam().send, identityOf: (o) => { seen.identity = o.client; return testIdentity(o); }, askBroker: ({ client }) => { seen.ask = client; return TEST_BROKER; }, runTestsWith: fakeTests() });
    assert.equal(run.code, 0);
    assert.equal(seen.identity, exe, "the manifest is read beside the .exe, not beside the shim");
    assert.equal(seen.ask, exe, "the running broker is asked through the .exe, not the shim");
    fs.writeFileSync(shim, ["@echo off", `"${exe}" %*`].join("\r\n"));
    let sent = 0;
    await assert.rejects(compileTogether({ snapshot: snap, commit: "c".repeat(40), crates: ["a"], platform: "win32", arch: "x64", client: shim, env: {}, verdictFile: path.join(snap, "v.json"), storeDir: path.join(snap, ".calls2"), send: (call) => { sent += 1; return fakeSeam().send(call); }, identityOf: testIdentity, askBroker: () => TEST_BROKER, runTestsWith: fakeTests() }), (e) => e.code === "RK_BROKER_CLIENT_UNRESOLVED");
    assert.equal(sent, 0, "an unresolvable client dispatches nothing");
  } finally { fs.rmSync(snap, { recursive: true, force: true }); fs.rmSync(dir, { recursive: true, force: true }); }
});

test("test work stays inside 80% of the machine: programs at once times threads each", async () => {
  const { testWidth, testProgramsAtOnce } = await import("./tests.mjs");
  const { testKeyEnv } = await import("../test-env.mjs");
  // The Dell (20 cores): budget 16. 46 crates side by side: 16 programs, one thread each. Four: 4 programs, 4 threads each. One alone: all 16.
  assert.deepEqual(testWidth({ cpus: 20, programs: 46 }), { budget: 16, atOnce: 16, threads: 1 });
  assert.deepEqual(testWidth({ cpus: 20, programs: 4 }), { budget: 16, atOnce: 4, threads: 4 });
  assert.deepEqual(testWidth({ cpus: 20, programs: 1 }), { budget: 16, atOnce: 1, threads: 16 });
  assert.deepEqual(testWidth({ cpus: 20, programs: 3 }), { budget: 16, atOnce: 3, threads: 5 });
  // Never over the budget, whatever the machine or the list; never fewer than one of each.
  for (const cpus of [1, 2, 4, 8, 10, 20, 64]) for (const programs of [0, 1, 2, 7, 46, 216]) { const w = testWidth({ cpus, programs }); assert.ok(w.atOnce * w.threads <= w.budget, `${cpus}/${programs}`); assert.ok(w.atOnce >= 1 && w.threads >= 1); assert.equal(w.budget, Math.max(1, Math.floor(cpus * 0.8))); assert.ok(w.atOnce <= testProgramsAtOnce({ cpus })); }
  assert.deepEqual(testWidth({ cpus: 20, programs: 46, jobs: 3 }), { budget: 16, atOnce: 3, threads: 5 });

  // Through the runner on a 20-core machine: 6 programs side by side get 2 threads each and never more than 6 run; a quiet crate runs alone with 16.
  const { EventEmitter } = await import("node:events");
  let running = 0; let peak = 0; const seen = [];
  const spawn = (file, args, opts) => { running += 1; peak = Math.max(peak, running); seen.push([path.posix.basename(file), opts.env.RUST_TEST_THREADS, args]); const c = new EventEmitter(); c.pid = 1; c.stdout = new EventEmitter(); c.stderr = new EventEmitter(); setTimeout(() => { running -= 1; c.emit("close", 0, null); }, 5); return c; };
  const names = ["a", "b", "c", "d", "e", "f"];
  const crates = [...names.map((name) => ({ name, dir: "/s" })), { name: "q", dir: "/s", quiet: true }, { name: "s", dir: "/s", serialToo: true }];
  const r = await runTests({ executables: crates.map((c) => ({ path: `/t/${c.name}`, sha256: "ab".repeat(32), package_id: `path+file:///s/crates/${c.name}#0.1.0`, target: c.name })), crates, env: {}, cpus: 20, hashOf: () => "ab".repeat(32), spawn, record: (c) => c });
  assert.equal(r.counts.ran, 9);
  const of = (name) => seen.filter((x) => x[0] === name);
  for (const n of names) assert.equal(of(n)[0][1], "2", `${n}: 8 side-by-side programs on a budget of 16`);
  assert.equal(of("q")[0][1], "16", "a quiet crate runs alone with the whole budget");
  // A run that names one thread in its arguments keeps it, and gets no variable that could contradict it.
  const serial = of("s").find((x) => x[2].includes("--test-threads=1")); assert.equal(serial[1], undefined);
  assert.ok(peak <= 8, `peak ${peak}`);
  // The gate's own thread setting is not part of what a remembered pass is filed under: one more crate on the list loses nothing.
  assert.deepEqual(testKeyEnv({ A: "1", RUST_TEST_THREADS: "2" }), testKeyEnv({ A: "1", RUST_TEST_THREADS: "16" }));
  assert.deepEqual(testKeyEnv({ A: "1", RUST_TEST_THREADS: "2" }), [["A", "1"]]);
});

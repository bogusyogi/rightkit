import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { launchBackground, sidecarStagingCurrent, stageWebBuildOnce, startSidecarWarmups } from "./bin/rightkit-gate.mjs";
import { parseStageSidecarArgs } from "./stage-sidecar-command.mjs";

// GC-A35: the broker holds queued work while the gate does local work in the compile stage.

const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8");
const tmp = (name) => fs.mkdtempSync(path.join(os.tmpdir(), `rk-${name}-`));
const COMMIT = "0".repeat(40);
const TREE = "1".repeat(40);

// A fake background launcher: records the launch, and the child ends only when the test says so.
function fakeLauncher(events) {
  const children = [];
  const launch = (cmd, args, opts) => {
    const child = { args, opts, killed: false };
    child.done = new Promise((resolve) => { child.finish = (r = { status: 0, stdout: "{}", stderr: "" }) => { events.push(`sidecar-warm:done:${path.basename(args[3])}`); resolve(r); }; });
    child.kill = () => { child.killed = true; child.finish({ status: null, stdout: "", stderr: "", error: new Error("killed") }); };
    events.push(`sidecar-warm:submit:${path.basename(args[3])}`);
    children.push(child);
    return child;
  };
  return { launch, children };
}

const fakeCarrier = (events) => async () => ({ env: { RK_CARRIED: "1" }, carried: true, refusal: null, async finish() { events.push("carrier:finish"); return true; }, cleanup() {} });

function warmArgs({ dir, events, launcher, overrides = {}, configs = ["app/right-release.config.mjs"], executor = { kind: "broker" } }) {
  const snap = path.join(dir, "snap");
  fs.mkdirSync(snap, { recursive: true });
  return {
    o: { env: { PATH: "x" }, out: (l) => events.push(`out:${l}`), err: (l) => events.push(`err:${l}`), platform: "win32", arch: "x64", launchBackground: launcher.launch, carrierForChildren: fakeCarrier(events), sidecarStagingCurrent: () => false, ...overrides },
    ds: { path: snap, commit: COMMIT, tree: TREE }, root: dir, git: () => ({ status: 1 }), configs, appDir: ".", cli: path.join(dir, "cli.mjs"), commonDir: dir, commit: COMMIT, tree: TREE, stage: "compile", executor,
  };
}

test("GC-A35: the warm-up submits stage-sidecar --prebuild-only for each stale config before it returns, and settle waits for the child", async () => {
  const dir = tmp("warm-a"); const events = [];
  try {
    const launcher = fakeLauncher(events);
    const warm = await startSidecarWarmups(warmArgs({ dir, events, launcher, configs: ["a/right-release.config.mjs", "b/right-release.config.mjs"] }));
    assert.equal(warm.started, 2);
    assert.deepEqual(launcher.children.map((c) => c.args.slice(1)).map((a) => [a[0], a[2].endsWith("right-release.config.mjs"), a[3], a[4]]), [["stage-sidecar", true, "--prebuild-only", "--json"], ["stage-sidecar", true, "--prebuild-only", "--json"]]);
    assert.equal(launcher.children[0].opts.env.RK_CARRIED, "1", "each warm-up child runs under its own carrier, so the broker receipts are read for it");
    assert.equal(launcher.children[0].opts.env.RIGHTKIT_BUILD_MODE, "release");
    assert.ok(!launcher.children[0].args.includes("--target"), "the same target the staging step resolves");
    let settled = false;
    const wait = warm.settle().then(() => { settled = true; });
    await new Promise((r) => setImmediate(r));
    assert.equal(settled, false, "settle waits for the broker builds");
    launcher.children[0].finish(); launcher.children[1].finish();
    await wait;
    assert.deepEqual(events.filter((e) => e.startsWith("carrier:")), ["carrier:finish", "carrier:finish"]);
    assert.ok(events.some((e) => /its cargo builds are done on the broker/.test(e)));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A35: the warm-up submits nothing off a broker, with no sidecar config, or when every staging is current", async () => {
  const dir = tmp("warm-b"); const events = [];
  try {
    const launcher = fakeLauncher(events);
    assert.equal((await startSidecarWarmups(warmArgs({ dir, events, launcher, executor: { kind: "direct" } }))).started, 0);
    assert.equal((await startSidecarWarmups(warmArgs({ dir, events, launcher, configs: [] }))).started, 0);
    assert.equal((await startSidecarWarmups(warmArgs({ dir, events, launcher, overrides: { sidecarStagingCurrent: () => true } }))).started, 0);
    assert.equal(launcher.children.length, 0);
    assert.ok(events.some((e) => /every sidecar staging is current/.test(e)));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A35: a failed warm-up is reported and never fails the stage; a stop kills the child", async () => {
  const dir = tmp("warm-c"); const events = [];
  try {
    const launcher = fakeLauncher(events);
    const warm = await startSidecarWarmups(warmArgs({ dir, events, launcher }));
    launcher.children[0].finish({ status: 1, stdout: "", stderr: "boom" });
    assert.equal(await warm.settle(), true);
    assert.ok(events.some((e) => /did not finish \(exit 1\); the staging step builds it and reports any failure/.test(e)));
    const warm2 = await startSidecarWarmups(warmArgs({ dir, events, launcher }));
    await warm2.settle({ stop: true });
    assert.equal(launcher.children[1].killed, true);
    assert.ok(events.some((e) => /stopped: the stage is failing/.test(e)));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A35: a carrier refusal or a launch error skips only that warm-up", async () => {
  const dir = tmp("warm-d"); const events = [];
  try {
    const refused = warmArgs({ dir, events, launcher: fakeLauncher(events), overrides: { carrierForChildren: async () => ({ refusal: "no broker", env: {}, carried: false, async finish() { return true; } }) } });
    assert.equal((await startSidecarWarmups(refused)).started, 0);
    const throws = warmArgs({ dir, events, launcher: fakeLauncher(events), overrides: { launchBackground: () => { throw new Error("spawn failed"); } } });
    assert.equal((await startSidecarWarmups(throws)).started, 0);
    assert.ok(events.some((e) => /skipped \(no broker\); the staging step reports it/.test(e)));
    assert.ok(events.some((e) => /did not start \(spawn failed\); the staging step builds it/.test(e)));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A35: broker builds are submitted before web-build runs and settle only after web-build ended; the dist-dependent compile waits for both", async () => {
  const dir = tmp("warm-order"); const events = [];
  try {
    const snap = path.join(dir, "snap");
    fs.mkdirSync(path.join(snap, ".rustright"), { recursive: true });
    fs.writeFileSync(path.join(snap, ".rustright", "compile-inputs.json"), JSON.stringify({ inputs: ["dist/index.html"] }));
    const launcher = fakeLauncher(events);
    const base = warmArgs({ dir, events, launcher });
    const web = {
      o: {
        ...base.o,
        spawnInherit: (cmd, a) => {
          // The local step. By now the broker already holds the sidecar builds, and they are still running.
          events.push("web-build:start");
          assert.equal(launcher.children.length, 1, "the sidecar builds were submitted before the local step began");
          assert.equal(launcher.children[0].killed, false);
          fs.mkdirSync(path.join(snap, "dist"), { recursive: true });
          fs.writeFileSync(path.join(snap, "dist", "index.html"), "<html></html>");
          events.push("web-build:end");
          return { status: 0 };
        },
        webBuildCacheKey: () => null,
        readFile: () => "export default { web: { build: {} } };",
        treeEntries: () => [], dependencyDirs: () => [],
        walkSnapshot: () => ({ problems: [], entries: [{ path: "dist/index.html", type: "file", size: 13, sha256: "a".repeat(64), execBit: false }] }),
      },
      ds: base.ds, root: dir, git: (...args) => (args[0] === "ls-tree" ? { status: 0, stdout: "app/right-release.config.mjs\0" } : { status: 1 }), appDir: ".", cli: "unused", commonDir: dir, commit: COMMIT, tree: TREE, stage: "compile",
    };
    const warm = await startSidecarWarmups({ ...base, o: web.o });
    const sequence = (async () => {
      assert.equal(await stageWebBuildOnce(web), true);
      launcher.children[0].finish();            // the broker finishes the sidecar builds while web-build ran or just after
      await warm.settle();
      events.push("tauri-compile:submit");      // the compile that reads dist: only now
      assert.ok(fs.existsSync(path.join(snap, "dist", "index.html")), "dist exists when the dist-dependent build is submitted");
    })();
    await sequence;
    const order = events.filter((e) => /^(sidecar-warm|web-build|tauri-compile)/.test(e) || /^carrier:/.test(e));
    assert.deepEqual(order, ["sidecar-warm:submit:right-release.config.mjs", "web-build:start", "web-build:end", "sidecar-warm:done:right-release.config.mjs", "carrier:finish", "tauri-compile:submit"]);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A35: the compile stage orders warm-up, web-build, identity, settle, sidecar staging and the app compile as the contract says", () => {
  const gate = read("./bin/rightkit-gate.mjs");
  const stageAt = gate.indexOf('else if (stage === "compile") {');
  const packageAt = gate.indexOf('else if (stage === "package") {', stageAt);
  const body = gate.slice(stageAt, packageAt);
  const at = (needle) => { const i = body.indexOf(needle); assert.ok(i > 0, `${needle} is in the compile stage`); return i; };
  const warm = at("await startSidecarWarmups(");
  const web = at("ok = await stageWebBuildOnce(");
  const identity = at("ok = await stageWindowsIdentityOnce(");
  const settle = at("finally { if (sidecarWarm) await sidecarWarm.settle(");
  // AA04 (Pulse Tier 1 t8): beside a running warm-up the staging comes before the settle and stages each sidecar as it lands; without
  // one (no warm-up started) it stays after the settle.
  const beside = at("ok = await stageSidecarsOnce({ o, ds, root, git, configs: sidecarConfigs, appDir, cli, commonDir, commit, tree, stage, executor, warmPids: sidecarWarm.pids });");
  const sidecars = body.indexOf("ok = await stageSidecarsOnce(", settle);
  const compile = at("if (ok) ok = (await (o.runCompile ??");
  assert.ok(warm < web && web < identity && identity < beside && beside < settle && settle < sidecars && sidecars < compile, "warm-up < web-build < identity < staging beside the warm-up < settle < staging without one < app compile");
  assert.match(body.slice(settle - 80, settle + 160), /finally \{ if \(sidecarWarm\) await sidecarWarm\.settle\(\{ stop: !webAndIdentity \|\| !ok \|\| earlyFailed\(\) \}\); \}/, "the warm-up is settled on every path, killed when the stage or the early app compile fails");
  // On a broker host the app compile pass starts right after web-build, plans and looks up its rows beside identity, the
  // warm-up and the staging, and sends only when its gate opens after the staging (AA04, JOB_GAP).
  const early = at("early = startEarlyCompile();");
  const release = at("early.release(ok);");
  assert.ok(web < early && early < identity && sidecars < release && release < compile, "web-build < early app compile start < identity; staging < gate release");
  assert.match(body, /dispatchGate: gate/, "the early pass gets the gate");
  assert.ok(body.slice(identity, beside).includes("if (ok && parkedPackage?.failure()) ok = false;"), "the parked-build guard still sits between identity and sidecar staging");
});

test("AA04: a clippy/doc pass first starts the warm-up parked beside it and releases it as the pass's last broker job is sent", () => {
  // Pulse Tier 1 t8 (gate 0.6.97 c098aecd3): the warm-up started only after that pass returned; its startup, preflight and five
  // serial metadata calls left the broker idle 9.0 s before pulse-windows was sent.
  const gate = read("./bin/rightkit-gate.mjs");
  const stageAt = gate.indexOf('else if (stage === "compile") {');
  const body = gate.slice(stageAt, gate.indexOf('else if (stage === "package") {', stageAt));
  const parked = body.indexOf("parked: true }");
  const prePass = body.indexOf("preSidecarFastDiag: true");
  assert.ok(parked > 0 && prePass > 0 && parked < prePass, "the parked warm-up starts before the clippy/doc pass");
  assert.match(body.slice(prePass, prePass + 400), /onClassBSent: \(\) => sidecarWarm\.open\(\)/, "the pass opens the barrier from its all-sent hook");
  assert.match(gate, /\.\.\.\(o\.onClassBSent \? \{ onClassBSent: o\.onClassBSent \} : \{\}\)/, "the hook reaches the scan pass");
  const warm = gate.slice(gate.indexOf("export async function startSidecarWarmups("), gate.indexOf("export const stageWebBuildOnce"));
  assert.match(warm, /\.\.\.cleanEnv, \.\.\.run\.env, \.\.\.barrierEnv,/, "the warm-up child gets the barrier");
  assert.match(warm, /settle\(\{ stop = false \} = \{\}\) \{\n\s+if \(barrier\) sayBarrier\(stop \? \{ stop:/, "settle answers the barrier before waiting, so a parked child never hangs");
  const sidecar = read("./stage-sidecar.mjs");
  const groups = sidecar.indexOf("const groups = cargoBinGroups(entries, ctx);");
  const wait = sidecar.indexOf("await (ctx.awaitBarrier ?? awaitStartBarrier)", groups);
  const send = sidecar.indexOf("runCargoOnThread(call.slice(1)", groups);
  assert.ok(groups > 0 && wait > groups && send > wait, "stage-sidecar plans its groups, then parks, then sends");
});

test("GC-A35: stage-sidecar takes --prebuild-only, and prebuild mode returns before any claim or write", () => {
  assert.equal(parseStageSidecarArgs(["--config", "c.mjs", "--prebuild-only", "--json"], "/x").prebuildOnly, true);
  assert.equal(parseStageSidecarArgs(["--config", "c.mjs"], "/x").prebuildOnly, false);
  const src = read("./stage-sidecar.mjs");
  const early = src.indexOf("if (prebuildOnly) {");
  assert.ok(early > 0);
  for (const writer of ["claimNativeOutputs(plan, ctx)", "claimRuntimeNotices(plan, ctx)", "const loaded = await loadMediaCatalogOf", "stageCargoBin(entry, ctx)", "fs.writeFileSync(receiptFile"]) {
    assert.ok(src.indexOf(writer, early) > early, `${writer} comes after the prebuild-only return`);
  }
  assert.match(src.slice(early, early + 1800), /return \{ prebuildOnly: true/);
});

test("GC-A35: sidecarStagingCurrent is false with no recorded staging and with an unrelated state file", () => {
  const dir = tmp("warm-cur");
  try {
    const snap = path.join(dir, "snaps", "s1");
    fs.mkdirSync(snap, { recursive: true });
    const args = { o: { env: {}, rustupChannelManifests: () => [] }, ds: { path: snap }, git: null, commit: COMMIT, tree: TREE, config: "app/right-release.config.mjs", key: "x86_64-pc-windows-msvc" };
    assert.equal(sidecarStagingCurrent(args), false);
    const state = path.join(dir, "sidecar-state", "s1");
    fs.mkdirSync(state, { recursive: true });
    fs.writeFileSync(path.join(state, "junk.json"), "{}");
    assert.equal(sidecarStagingCurrent(args), false, "an unrelated state file is not a match");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A35: launchBackground sends the child's output to files and reports status, stdout and stderr", async () => {
  const child = launchBackground(process.execPath, ["-e", "process.stdout.write('o'.repeat(200000)); process.stderr.write('e'); process.exit(3)"], { env: process.env });
  const r = await child.done;
  assert.equal(r.status, 3);
  assert.equal(r.stdout.length, 200000);
  assert.equal(r.stderr, "e");
  const killed = launchBackground(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { env: process.env });
  killed.kill();
  const k = await killed.done;
  assert.notEqual(k.status, 0);
});

import { test } from "node:test";
import assert from "node:assert/strict";
import { UPDATE_MESSAGES, createNativeAutoUpdateClient, createNativeUpdateClient, createUpdateFlow } from "../dist/native/index.js";
import { createUpdateSession } from "../dist/session.js";

const checkAvailable = (extra = {}) => ({
  available: true, kind: "patch", version: "0.2.0", eligible: true, refusal: "none", handleId: "h1", checkedAt: 1, fresh: true, ...extra,
});
const checkCurrent = { available: false, eligible: false, refusal: "none", checkedAt: 1, fresh: true };
const releaseStatus = (patchVersion, updateVersion = null) => ({
  schema: 1, appKey: "example", platform: "macos", patchVersion, updateVersion,
});
const downloaded = { handleId: "h1", state: "downloaded", message: "none" };
const installing = { state: "installing", message: "none" };

function transport(handlers) {
  const calls = [];
  return {
    calls,
    async invoke(command, args) {
      calls.push(command);
      const handler = handlers[command];
      if (handler === undefined) throw new Error(`unexpected command ${command}`);
      return typeof handler === "function" ? handler(args) : handler;
    },
    async listen() { return () => {}; },
  };
}

function memoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => { map.set(key, value); },
    removeItem: (key) => { map.delete(key); },
    has: (key) => map.has(key),
  };
}

function harness(handlers, options = {}) {
  const t = transport(handlers);
  const storage = options.storage ?? memoryStorage();
  const opened = [];
  const logged = [];
  const flow = createUpdateFlow({
    transport: t,
    appVersion: options.appVersion ?? "0.2.0",
    appKey: "example",
    installerPaths: { macos: "mac/current/Example.dmg", windows: "windows/current/Example_x64-setup.exe" },
    isMacOS: options.isMacOS ?? (() => true),
    openExternal: async (url) => { opened.push(url); },
    storage,
    checkCacheKey: "test.updateCheck",
    checkCacheTtlMs: options.ttl ?? 60_000,
    legacyStorageKeys: options.legacyStorageKeys,
    logEvent: (name) => logged.push(name),
  });
  return { t, flow, storage, opened, logged };
}

function run(flow) {
  const seen = { version: "", tier: null, states: [] };
  return flow.checkForUpdate(
    (v) => { seen.version = v; },
    (s) => { seen.states.push(s); },
    (tier) => { seen.tier = tier; },
  ).then((state) => ({ state, seen }));
}

test("an available eligible update is checked, then downloaded, installed and relaunched", async () => {
  const { t, flow } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: downloaded,
    rightkit_update_install: installing,
    rightkit_update_relaunch: () => undefined,
  });
  const { state, seen } = await run(flow);
  assert.equal(state, "available");
  assert.equal(seen.version, "0.2.0");
  assert.equal(seen.tier, "patch");
  const states = [];
  const installed = await flow.installPendingUpdate((s) => states.push(s));
  assert.equal(installed, "installing");
  assert.deepEqual(states, ["installing"]);
  assert.deepEqual(t.calls.slice(-4), ["rightkit_update_check", "rightkit_update_download", "rightkit_update_install", "rightkit_update_relaunch"]);
});

test("install with no pending check does nothing", async () => {
  const { flow, t } = harness({});
  assert.equal(await flow.installPendingUpdate(() => {}), "idle");
  assert.equal(t.calls.length, 0);
});

test("a failed relaunch after a completed install still reports installing", async () => {
  const { flow } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: downloaded,
    rightkit_update_install: installing,
    rightkit_update_relaunch: () => { throw new Error("refused"); },
  });
  await run(flow);
  assert.equal(await flow.installPendingUpdate(() => {}), "installing");
});

const restartRequired = () => { throw { code: "busy", message: "restartRequired" }; };
const installedStatus = { state: "installed", version: "0.3.0", kind: "patch", message: "restartRequired" };

test("a check after an install says restart and installing again relaunches, with and without a stored check", async () => {
  for (const seeded of [false, true]) {
    let check = () => checkCurrent;
    const { flow, t } = harness({
      rightkit_update_check: () => check(),
      rightkit_update_status: installedStatus,
      rightkit_update_release_status: () => releaseStatus(seeded ? null : "0.3.0"),
      rightkit_update_relaunch: () => undefined,
    }, { ttl: 0 });
    if (seeded) assert.equal((await run(flow)).state, "current");
    check = restartRequired;
    t.calls.length = 0;
    const { state, seen } = await run(flow);
    assert.equal(state, "installing");
    assert.equal(seen.version, "0.3.0");
    assert.equal(seen.tier, "patch");
    assert.equal(flow.hasPendingExternalUpdate(), false);
    assert.equal(await flow.checkForBackgroundUpdate(), null);
    assert.equal(await flow.installPendingUpdate(() => {}), "installing");
    assert.deepEqual(t.calls, ["rightkit_update_check", "rightkit_update_status", "rightkit_update_check", "rightkit_update_relaunch"]);
  }
});

test("the native client answers ready, not an error, while an installed update waits for the restart", async () => {
  const seen = [];
  const client = createNativeAutoUpdateClient(
    createNativeUpdateClient(transport({ rightkit_update_check: restartRequired, rightkit_update_status: installedStatus })),
    { onStatus: (status) => seen.push(status.kind) },
  );
  assert.deepEqual(await client.checkOnce(), { kind: "ready", version: "0.3.0", tier: "patch" });
  assert.deepEqual(seen, ["checking", "ready"]);
});

test("a refused relaunch is told and the next check asks for the restart, not for a download", async () => {
  const errors = [];
  let calls = 0;
  const { flow } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: downloaded,
    rightkit_update_install: installing,
    rightkit_update_status: installedStatus,
    rightkit_update_relaunch: () => { calls += 1; throw new Error("refused"); },
  });
  await run(flow);
  assert.equal(await flow.installPendingUpdate(() => {}, (message) => errors.push(message)), "installing");
  assert.deepEqual(errors, [UPDATE_MESSAGES.restartRequired]);
  assert.equal((await run(flow)).state, "installing");
  assert.equal(flow.hasPendingExternalUpdate(), false);
  await flow.installPendingUpdate(() => {});
  assert.equal(calls, 2);
});

test("an install refused because another window installed first restarts instead of failing", async () => {
  const { flow, t } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: restartRequired,
    rightkit_update_relaunch: () => undefined,
  });
  await run(flow);
  assert.equal(await flow.installPendingUpdate(() => {}), "installing");
  assert.equal(t.calls.at(-1), "rightkit_update_relaunch");
  assert.equal(flow.hasPendingExternalUpdate(), false);
});

test("installing again after a refused relaunch restarts through the client and through a session", async () => {
  for (const withSession of [false, true]) {
    let relaunches = 0;
    const relaunch = () => { relaunches += 1; if (relaunches === 1) throw new Error("refused"); };
    const host = transport({
      rightkit_update_check: checkAvailable(), rightkit_update_download: downloaded, rightkit_update_install: installing,
    });
    const native = createNativeUpdateClient(host);
    const session = createUpdateSession(
      (hooks) => createNativeAutoUpdateClient(native, { onStatus: hooks.onStatus, onError: hooks.onError }),
      { transport: host, relaunch },
    );
    const client = createNativeAutoUpdateClient(native, { relaunch, keepReadyOnRelaunchFailure: true });
    const install = () => (withSession ? session.installAndRelaunch() : client.installAvailable());
    await (withSession ? session.check() : client.checkOnce());
    await install().catch(() => undefined);
    assert.equal(relaunches, 1);
    assert.equal((await install()).kind, "ready");
    assert.equal(relaunches, 2);
    assert.equal(host.calls.filter((c) => c === "rightkit_update_install").length, 1);
  }
});

test("the client restarts when another window installed first, found at the download or at the install", async () => {
  for (const at of ["rightkit_update_download", "rightkit_update_install"]) {
    let relaunches = 0;
    const host = transport({
      rightkit_update_check: checkAvailable(), rightkit_update_download: downloaded, rightkit_update_install: installing,
      rightkit_update_status: installedStatus, [at]: restartRequired,
    });
    const client = createNativeAutoUpdateClient(createNativeUpdateClient(host), { relaunch: () => { relaunches += 1; } });
    await client.checkOnce();
    assert.deepEqual(await client.installAvailable(), { kind: "ready", version: "0.3.0", tier: "patch" });
    assert.equal(relaunches, 1);
    await client.installAvailable();
    assert.equal(relaunches, 2);
  }
});

test("a licence refusal at check time shows the licence state, not a failure", async () => {
  const { flow } = harness({ rightkit_update_check: checkAvailable({ eligible: false, refusal: "notLicensed", handleId: undefined }) });
  const { state } = await run(flow);
  assert.equal(state, "license-required");
});

test("a licence refusal on download shows the licence state", async () => {
  const { flow } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: { handleId: "h1", state: "refused", reason: "expired", message: "expired" },
  });
  await run(flow);
  assert.equal(await flow.installPendingUpdate(() => {}), "license-required");
});

test("no live update with a newer paid release names the licence state with tier update", async () => {
  const { flow } = harness({
    rightkit_update_check: checkCurrent,
    rightkit_update_release_status: releaseStatus(null, "0.3.0"),
  });
  const { state, seen } = await run(flow);
  assert.equal(state, "license-required");
  assert.equal(seen.version, "0.3.0");
  assert.equal(seen.tier, "update");
});

test("a paid release that is not newer than the running build is current", async () => {
  const { flow } = harness({
    rightkit_update_check: checkCurrent,
    rightkit_update_release_status: releaseStatus(null, "0.2.0"),
  });
  assert.equal((await run(flow)).state, "current");
});

test("a live check that fails falls back to the public release status and stages the manual download", async () => {
  const { flow, opened } = harness({
    rightkit_update_check: () => { throw new Error("network down"); },
    rightkit_update_release_status: releaseStatus("0.2.1"),
  });
  const { state, seen } = await run(flow);
  assert.equal(state, "available-external");
  assert.equal(seen.version, "0.2.1");
  assert.equal(flow.hasPendingExternalUpdate(), true);
  await flow.openPendingExternalUpdate();
  assert.equal(opened.length, 1);
  assert.ok(opened[0].endsWith("/mac/current/Example.dmg"), opened[0]);
});

test("the Windows installer path is staged on a non-macOS host", async () => {
  const { flow, opened } = harness({
    rightkit_update_check: () => { throw new Error("network down"); },
    rightkit_update_release_status: releaseStatus("0.2.1"),
  }, { isMacOS: () => false });
  await run(flow);
  await flow.openPendingExternalUpdate();
  assert.ok(opened[0].endsWith("/windows/current/Example_x64-setup.exe"), opened[0]);
});

test("an offline live check falls back to the public release status", async () => {
  const { flow } = harness({
    rightkit_update_check: checkAvailable({ eligible: false, refusal: "offline", available: true, handleId: undefined }),
    rightkit_update_release_status: releaseStatus(null),
  });
  assert.equal((await run(flow)).state, "current");
});

test("an unparseable public version never counts as newer and never fails the check", async () => {
  const { flow } = harness({
    rightkit_update_check: () => { throw new Error("network down"); },
    rightkit_update_release_status: releaseStatus("not-a-version", "also-bad"),
  });
  assert.equal((await run(flow)).state, "current");
  assert.equal(flow.hasPendingExternalUpdate(), false);
});

test("a fresh current result is persisted and served inside the TTL without a network call", async () => {
  const { flow, t, storage } = harness({
    rightkit_update_check: checkCurrent,
    rightkit_update_release_status: releaseStatus(null),
  });
  assert.equal((await run(flow)).state, "current");
  assert.equal(storage.has("test.updateCheck"), true);
  const again = await run(flow);
  assert.equal(again.state, "current");
  assert.equal(t.calls.filter((c) => c === "rightkit_update_check").length, 1);
});

test("a result that is outside the TTL runs a real check again", async () => {
  const { flow, t } = harness({
    rightkit_update_check: checkCurrent,
    rightkit_update_release_status: releaseStatus(null),
  }, { ttl: 0 });
  await run(flow);
  await run(flow);
  assert.equal(t.calls.filter((c) => c === "rightkit_update_check").length, 2);
});

test("an install failure surfaces the native message, logs the event and stages the manual download on a patch", async () => {
  const { flow, logged, opened } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: { handleId: "h1", state: "failed", message: "verifyFailed" },
    rightkit_update_release_status: releaseStatus(null),
  });
  await run(flow);
  let error = "";
  const state = await flow.installPendingUpdate(() => {}, (m) => { error = m; });
  assert.equal(state, "install-failed");
  assert.equal(error, UPDATE_MESSAGES.verifyFailed);
  assert.deepEqual(logged, ["update:install-failed"]);
  assert.equal(flow.hasPendingExternalUpdate(), true);
  await flow.openPendingExternalUpdate();
  assert.equal(opened.length, 1);
});

test("the install handle is kept after a failure so the install can be retried", async () => {
  let attempts = 0;
  const { flow, t } = harness({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: () => { attempts += 1; return attempts === 1 ? { handleId: "h1", state: "failed", message: "networkUnavailable" } : downloaded; },
    rightkit_update_install: installing,
    rightkit_update_relaunch: () => undefined,
  });
  await run(flow);
  assert.equal(await flow.installPendingUpdate(() => {}, () => {}), "install-failed");
  assert.equal(await flow.installPendingUpdate(() => {}), "installing");
  assert.equal(t.calls.filter((c) => c === "rightkit_update_download").length, 2);
});

test("a blank app version is refused, since the build did not set it", () => {
  assert.throws(() => harness({}, { appVersion: "   " }), /app version/);
});

test("legacy storage keys are removed once when the flow is created", () => {
  const storage = memoryStorage({ "old.key": "x", "keep.key": "y" });
  harness({}, { storage, legacyStorageKeys: ["old.key"] });
  assert.equal(storage.has("old.key"), false);
  assert.equal(storage.has("keep.key"), true);
});

test("the updates adapter maps a current result and refuses an install with nothing pending", async () => {
  const { flow } = harness({
    rightkit_update_check: checkCurrent,
    rightkit_update_release_status: releaseStatus(null),
  });
  const adapter = flow.createUpdatesAdapter();
  assert.deepEqual(await adapter.check(), { kind: "up_to_date" });
  assert.deepEqual(await adapter.install(), { kind: "error", message: "No update is ready to install. Check for updates first." });
});

test("the updates adapter offers the staged manual download", async () => {
  const { flow, opened } = harness({
    rightkit_update_check: () => { throw new Error("network down"); },
    rightkit_update_release_status: releaseStatus("0.2.1"),
  });
  const adapter = flow.createUpdatesAdapter();
  assert.equal(adapter.manualDownload.pending(), false);
  await adapter.check();
  assert.equal(adapter.manualDownload.pending(), true);
  await adapter.manualDownload.open();
  assert.equal(opened.length, 1);
  assert.ok(opened[0].endsWith("/mac/current/Example.dmg"), opened[0]);
});

test("the background check announces an eligible update only", async () => {
  const eligible = harness({ rightkit_update_check: checkAvailable() }).flow;
  assert.deepEqual(await eligible.checkForBackgroundUpdate(), { version: "0.2.0", tier: "patch" });
  const ineligible = harness({ rightkit_update_check: checkAvailable({ eligible: false, refusal: "notLicensed", handleId: undefined }) }).flow;
  assert.equal(await ineligible.checkForBackgroundUpdate(), null);
});

function autoClient(options, handlers = {}) {
  const t = transport({
    rightkit_update_check: checkAvailable(),
    rightkit_update_download: downloaded,
    rightkit_update_install: installing,
    ...handlers,
  });
  const statuses = [];
  const client = createNativeAutoUpdateClient(createNativeUpdateClient(t), {
    ...options,
    onStatus: (status) => statuses.push(status.kind),
  });
  return { t, client, statuses };
}

test("a check installs by itself only when the app says so", async () => {
  const off = autoClient({ shouldAutoInstall: () => false });
  assert.equal((await off.client.checkOnce()).kind, "available");
  assert.deepEqual(off.t.calls, ["rightkit_update_check"]);

  const on = autoClient({ shouldAutoInstall: async () => true });
  assert.equal((await on.client.checkOnce()).kind, "ready");
  assert.deepEqual(on.t.calls, ["rightkit_update_check", "rightkit_update_download", "rightkit_update_install"]);
});

test("a busy app defers an install before the download and can install later", async () => {
  let idle = false;
  const { t, client } = autoClient({ canInstall: () => idle, shouldAutoInstall: () => true, deferReason: () => "app_busy" });
  assert.deepEqual(await client.checkOnce(), { kind: "deferred", version: "0.2.0", tier: "patch", reason: "app_busy" });
  assert.deepEqual(t.calls, ["rightkit_update_check"]);
  idle = true;
  assert.equal((await client.installAvailable()).kind, "ready");
});

test("an update the licence does not cover is never installed by itself", async () => {
  const { t, client } = autoClient(
    { shouldAutoInstall: () => true },
    { rightkit_update_check: checkAvailable({ kind: "update", eligible: false, refusal: "notLicensed", handleId: undefined }) },
  );
  const status = await client.checkOnce();
  assert.equal(status.kind, "available");
  assert.equal(status.eligible, false);
  assert.deepEqual(t.calls, ["rightkit_update_check"]);
});

test("an update found more than an hour ago is looked up again and then installed", async (context) => {
  context.mock.timers.enable({ apis: ["Date"] });
  let checks = 0;
  const { t, client } = autoClient({}, {
    rightkit_update_check: () => checkAvailable({ handleId: `h${++checks}` }),
    rightkit_update_download: ({ handleId }) => ({ handleId, state: "downloaded", message: "none" }),
    rightkit_update_install: ({ handleId }) => (handleId === "h2" ? installing : { state: "refused", reason: "stale", message: "updateRefused" }),
  });
  await client.checkOnce();
  context.mock.timers.tick(90 * 60_000);
  assert.equal((await client.installAvailable()).kind, "ready");
  assert.deepEqual(t.calls, ["rightkit_update_check", "rightkit_update_check", "rightkit_update_download", "rightkit_update_install"]);
});

test("a second install request joins the first", async () => {
  const { t, client } = autoClient({ canInstall: async () => true });
  await client.checkOnce();
  const [first, second] = await Promise.all([client.installAvailable(), client.installAvailable()]);
  assert.equal(first.kind, "ready");
  assert.equal(second.kind, "ready");
  assert.equal(t.calls.filter((call) => call === "rightkit_update_download").length, 1);
});

test("an app that got busy during the download keeps the downloaded update for later", async () => {
  let idle = true;
  const { t, client } = autoClient(
    { canInstall: () => idle },
    { rightkit_update_download: () => { idle = false; return downloaded; } },
  );
  await client.checkOnce();
  assert.equal((await client.installAvailable()).kind, "deferred");
  assert.ok(!t.calls.includes("rightkit_update_install"));
  idle = true;
  assert.equal((await client.installAvailable()).kind, "ready");
  assert.equal(t.calls.filter((call) => call === "rightkit_update_download").length, 1);
});

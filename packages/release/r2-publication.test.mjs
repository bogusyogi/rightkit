import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { LATE_LOOK_MS, publishR2 } from "./r2-publication.mjs";

const REGISTER_TRIES = 3; // the POSTs sent for an answer the feed does not settle

// A stand-in for the R2 store and the registration service. Nothing real is called: objects live in a Map, the customer feed
// names whatever a committed registration said, and a test decides what each POST answers.
const OLD = Buffer.from("previous installer bytes");
const NEW = Buffer.from("new installer bytes");
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const KEY = "fixture/installers/windows/current/app.exe";
const TARGET = "windows-x86_64";
const URL_NEW = "https://downloads.example.test/" + KEY;
const RELEASE_ID = "fixture-1.1.0-aaaaaaaa";

function fixtureR2(dir) {
  const file = path.join(dir, "new.exe");
  writeFileSync(file, NEW);
  const object = { bucket: "rightapps-downloads", key: KEY, immutable: false, sha256: sha(NEW), sizeBytes: NEW.length, artifact: { file, sha256: sha(NEW), sizeBytes: NEW.length } };
  const body = {
    appKey: "fixture", version: "1.1.0", channel: "stable", platform: "windows",
    manifest: { version: "1.1.0", tier: "patch", notes: "n", pub_date: "2026-12-26T00:00:00.000Z", platforms: { [TARGET]: { signature: "new-signature", url: URL_NEW } } },
    artifacts: [], artifactManifest: {},
  };
  return { app: "fixture", platform: "win", tier: "patch", bucket: "rightapps-downloads", version: "1.1.0", body, objects: [object], route: "/v1/admin/apps/patches" };
}

function storeR2(plan) {
  let etags = 0;
  const feedState = { version: "1.0.0", latest: { tier: "patch", version: "1.0.0", platforms: { [TARGET]: { signature: "old-signature", url: "https://downloads.example.test/old.exe" } } } };
  const content = new Map([[KEY, { bytes: OLD, etag: '"etag-0"' }]]);
  const store = {
    content, registrations: [], feedDown: false, posted: null,
    commit() { feedState.version = plan.version; feedState.latest = { tier: "patch", version: plan.version, platforms: { [TARGET]: { signature: "new-signature", url: URL_NEW } } }; },
    async read(object, backupFile) {
      const item = content.get(object.key);
      if (!item) return null;
      if (backupFile) writeFileSync(backupFile, item.bytes);
      return { sha256: sha(item.bytes), sizeBytes: item.bytes.length, etag: item.etag };
    },
    async write(object, source, previous) {
      if (store.failWrites) throw new Error("R2 write refused");
      const item = content.get(object.key);
      if (previous ? !item || item.etag !== previous.etag : item) throw new Error("precondition failed for " + object.key);
      etags += 1;
      content.set(object.key, { bytes: readFileSync(source.file), etag: `"etag-${etags}"` });
    },
    async publicRead(object) { return store.read(object); },
    async feed() {
      if (store.feedDown) throw new Error("customer feed unreachable");
      return [{ target: TARGET, status: { schema: 1, platform: "windows", appKey: "fixture", patchVersion: feedState.version, updateVersion: null }, latest: feedState.latest }];
    },
    async register(body) {
      store.registrations.push(body.version);
      return store.onRegister({ attempt: store.registrations.length, commit: () => store.commit() });
    },
    onRegister: () => { throw new Error("no answer scripted"); },
  };
  return store;
}

function run(plan, store, dir, extra = {}) {
  return publishR2(plan, { store, stateDir: path.join(dir, "state"), lockDir: path.join(dir, "locks"), releaseId: RELEASE_ID, sealSha256: "a".repeat(64), sleep: async () => {}, pauseMs: 0, ...extra });
}

const status = (code, extra = {}) => Object.assign(new Error(`HTTP ${code}`), { status: code }, extra);
const timeout = () => Object.assign(new Error("request timed out"), { code: "ETIMEDOUT" });
const journalOf = (dir) => path.join(dir, "locks", "fixture-win-patch.json");

test("an answer lost once is settled by a second send of the same upsert", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = ({ attempt, commit }) => { if (attempt === 1) throw status(500); commit(); return "reg-2"; };
  const result = await run(plan, store, dir);
  assert.equal(result.status, "verified");
  assert.equal(store.registrations.length, 2, "the same upsert is sent again");
  assert.deepEqual(store.content.get(KEY).bytes, NEW);
});

test("500 on every try, with the feed still on the old version: the objects are restored and the error says so", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = () => { throw status(500); };
  await assert.rejects(run(plan, store, dir), (error) => /objects were restored/.test(error.message) && /right-release publish-update --release/.test(error.message));
  assert.equal(store.registrations.length, REGISTER_TRIES);
  assert.deepEqual(store.content.get(KEY).bytes, OLD, "the previous bytes are back under the feed's name");
});

test("a timeout after the registration was made is settled by the feed: no second send", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = ({ commit }) => { commit(); throw timeout(); };
  const result = await run(plan, store, dir);
  assert.equal(result.status, "verified");
  assert.equal(store.registrations.length, 1, "the feed names the new version, so the POST is not sent again");
  assert.deepEqual(store.content.get(KEY).bytes, NEW);
});

test("a timeout without the registration made is sent again and then made", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = ({ attempt, commit }) => { if (attempt === 1) throw timeout(); commit(); return "reg-2"; };
  const result = await run(plan, store, dir);
  assert.equal(result.status, "verified");
  assert.equal(store.registrations.length, 2);
});

test("429 is answered like a 500: sent again, then made", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = ({ attempt, commit }) => { if (attempt === 1) throw status(429); commit(); return "reg-2"; };
  const result = await run(plan, store, dir);
  assert.equal(result.status, "verified");
  assert.equal(store.registrations.length, 2);
});

test("a process killed between the POST and its answer leaves a journal that the same command settles", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  let journalSaysSent = null;
  store.onRegister = ({ commit }) => {
    journalSaysSent = JSON.parse(readFileSync(journalOf(dir), "utf8")).sent;
    commit();
    store.feedDown = true;
    throw timeout();
  };
  await assert.rejects(run(plan, store, dir), (error) => /journal is kept/.test(error.message));
  assert.equal(journalSaysSent, true, "the journal says the POST may have been made before it is sent");
  assert.ok(existsSync(journalOf(dir)), "the journal is still there");
  store.feedDown = false;
  const again = await run(plan, store, dir);
  assert.equal(again.status, "already-verified", "the same command finds the registration made and finishes");
  assert.equal(store.registrations.length, 1);
  assert.ok(!existsSync(journalOf(dir)), "the journal is removed once verified");
});

test("when the feed cannot be read after a failed POST nothing is changed, the journal is kept, and the command is named", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = () => { store.feedDown = true; throw status(500); };
  await assert.rejects(run(plan, store, dir), (error) => /Nothing was changed and the journal is kept/.test(error.message)
    && /users may have no working update/.test(error.message)
    && error.message.includes(`right-release publish-update --release ${RELEASE_ID} --platform win --tier patch`));
  assert.deepEqual(store.content.get(KEY).bytes, NEW, "the new bytes are not rolled back when the state is unknown");
  assert.ok(existsSync(journalOf(dir)));
});

test("a definite rejection on the first try restores the replaced objects, as before", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  store.onRegister = () => { throw status(403); };
  await assert.rejects(run(plan, store, dir), (error) => /restored/.test(error.message));
  assert.equal(store.registrations.length, 1);
  assert.deepEqual(store.content.get(KEY).bytes, OLD);
});

// Late looks: an answer that did not come after the last try is looked for once more, after LATE_LOOK_MS, before any rollback,
// and once more after the rollback, with the new objects put back if the registration arrived then.
function recorder() {
  const calls = [];
  const sleep = async (ms) => { calls.push(ms); };
  return { calls, sleep, late: () => calls.filter((ms) => ms === LATE_LOOK_MS).length };
}

test("a registration made between the last try and the first late look is settled by the feed, with no rollback", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  const rec = recorder();
  store.onRegister = () => { throw status(503); };
  const sleep = async (ms) => { await rec.sleep(ms); if (ms === LATE_LOOK_MS && rec.late() === 1) store.commit(); };
  const result = await run(plan, store, dir, { sleep });
  assert.equal(result.status, "verified");
  assert.equal(result.lateRegistration, undefined);
  assert.equal(store.registrations.length, REGISTER_TRIES);
  assert.equal(rec.late(), 1, "one late look before anything is rolled back");
  assert.deepEqual(store.content.get(KEY).bytes, NEW);
});

test("a registration made between the rollback and the second look puts the new objects back and says so", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  const rec = recorder();
  let bytesAtSecondLook = null;
  store.onRegister = () => { throw status(500); };
  const sleep = async (ms) => {
    await rec.sleep(ms);
    if (ms === LATE_LOOK_MS && rec.late() === 2) { bytesAtSecondLook = store.content.get(KEY).bytes; store.commit(); }
  };
  const result = await run(plan, store, dir, { sleep });
  assert.equal(result.status, "verified");
  assert.equal(result.lateRegistration, true);
  assert.match(result.note, /put back/);
  assert.deepEqual(bytesAtSecondLook, OLD, "the rollback had already run when the registration arrived");
  assert.deepEqual(store.content.get(KEY).bytes, NEW, "the new objects are back under the name the feed gives");
  assert.equal(store.registrations.length, REGISTER_TRIES, "no further POST is sent for the late registration");
});

test("a registration that never comes: both looks name the old version, the objects are restored and the error says so", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  const rec = recorder();
  store.onRegister = () => { throw status(500); };
  await assert.rejects(run(plan, store, dir, { sleep: rec.sleep }), (error) => /two looks/.test(error.message) && /objects were restored/.test(error.message));
  assert.equal(rec.late(), 2, "one look before and one after the rollback");
  assert.deepEqual(store.content.get(KEY).bytes, OLD);
});

test("a definite rejection waits for no late look", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  const rec = recorder();
  store.onRegister = () => { throw status(422); };
  await assert.rejects(run(plan, store, dir, { sleep: rec.sleep }), (error) => /restored/.test(error.message));
  assert.equal(rec.late(), 0);
  assert.deepEqual(store.content.get(KEY).bytes, OLD);
});

test("a late registration whose objects cannot be put back keeps the journal and names the command; the same command then finishes", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-r2-"));
  const plan = fixtureR2(dir);
  const store = storeR2(plan);
  const rec = recorder();
  store.onRegister = () => { throw status(500); };
  const sleep = async (ms) => {
    await rec.sleep(ms);
    if (ms === LATE_LOOK_MS && rec.late() === 2) { store.failWrites = true; store.commit(); }
  };
  await assert.rejects(run(plan, store, dir, { sleep }), (error) => /could not be put back/.test(error.message)
    && /journal is kept/.test(error.message)
    && error.message.includes(`right-release publish-update --release ${RELEASE_ID} --platform win --tier patch`));
  assert.ok(existsSync(journalOf(dir)), "the journal is kept");
  assert.deepEqual(store.content.get(KEY).bytes, OLD);

  store.failWrites = false;
  const registrationsBefore = store.registrations.length;
  const finished = await run(plan, store, dir, { sleep: rec.sleep });
  assert.equal(finished.status, "verified");
  assert.deepEqual(store.content.get(KEY).bytes, NEW, "the same command puts the new objects back");
  assert.equal(store.registrations.length, registrationsBefore, "the feed already names the new version: no second POST");
  assert.ok(!existsSync(journalOf(dir)));
});

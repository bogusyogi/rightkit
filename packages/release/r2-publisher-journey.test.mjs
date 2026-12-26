// The publisher that puts an app on R2, against a store in memory: nothing here reaches a network.
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { digestBytes } from "./publication-artifacts.mjs";
import { publishR2 } from "./r2-publication.mjs";

const TARGET = "windows-x86_64";
const evidence = (bytes) => ({ sha256: digestBytes(bytes), sizeBytes: bytes.length });

// A shop with version `live` in it, and a plan to bring `next`.
function shop(t, { live = "1.0.0", next = "1.0.1" } = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), "r2-publication-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const url = "https://example.test/app/current/app.exe";
  const bucket = new Map();
  const feed = [{ target: TARGET, status: {}, latest: null }];
  const serve = (version, signature) => {
    feed[0] = { target: TARGET, status: { patchVersion: version }, latest: { tier: "patch", version, platforms: { [TARGET]: { url, signature } } } };
  };
  const plan = (version, text = `the program ${version}`) => {
    const object = (key, body, immutable) => {
      const bytes = Buffer.from(body), file = path.join(dir, `built-${version}-${digestBytes(bytes).slice(0, 8)}`);
      writeFileSync(file, bytes);
      return { key, immutable, ...evidence(bytes), artifact: { file, bytes, ...evidence(bytes) } };
    };
    return {
      app: "app", platform: "win", tier: "patch", bucket: "b", version, route: "r2-rightapps",
      objects: [object(`app/${version}/app.exe`, text, true), object("app/current/app.exe", text, false), object("app/current/app.sig", `signature ${version}`, false)],
      body: { app: "app", version, manifest: { version, pub_date: "2026-12-26T00:00:00Z", platforms: { [TARGET]: { url, signature: `signature ${version}` } } } },
    };
  };
  const writes = [];
  const store = {
    feed: async () => structuredClone(feed),
    read: async ({ key }, saveTo) => {
      const bytes = bucket.get(key);
      if (!bytes) return null;
      if (saveTo) writeFileSync(saveTo, bytes);
      return evidence(bytes);
    },
    publicRead: async ({ key }) => (bucket.has(key) ? evidence(bucket.get(key)) : null),
    write: async ({ key }, artifact, expected) => { // as R2 does: only over what the writer saw
      const there = bucket.has(key) ? digestBytes(bucket.get(key)) : null;
      if (there !== (expected?.sha256 ?? null)) throw new Error(`precondition failed: ${key}`);
      writes.push(key);
      bucket.set(key, readFileSync(artifact.file));
    },
    register: async (body) => { serve(body.version, body.manifest.platforms[TARGET].signature); return "registered"; },
  };
  if (live) {
    for (const object of plan(live).objects) bucket.set(object.key, object.artifact.bytes);
    serve(live, `signature ${live}`);
  }
  const publish = (which, changes = {}, more = {}) => publishR2(which, {
    store: { ...store, ...changes }, stateDir: path.join(dir, `state-${which.version}`), lockDir: path.join(dir, "locks"), releaseId: `app-${which.version}-0123abcd`, sealSha256: "a".repeat(64), ...more,
  });
  const text = (key) => bucket.get(key)?.toString();
  return { dir, plan, publish, store, bucket, feed, writes, text, next: plan(next) };
}

const lives = (s, version) => {
  assert.equal(s.text("app/current/app.exe"), `the program ${version}`);
  assert.equal(s.text("app/current/app.sig"), `signature ${version}`);
  assert.equal(s.feed[0].latest.version, version);
};

test("a release replaces the one before it, and asked again it writes nothing", async (t) => {
  const s = shop(t);
  await s.publish(s.next);
  lives(s, "1.0.1");
  assert.equal(s.text("app/1.0.1/app.exe"), "the program 1.0.1");
  const before = s.writes.length;
  await s.publish(s.next);
  assert.equal(s.writes.length, before);
});

test("the first release of an app needs none before it", async (t) => {
  const s = shop(t, { live: null });
  await s.publish(s.next);
  lives(s, "1.0.1");
});

for (const [live, next] of [["1.0.2", "1.0.1"], ["1.10.0", "1.9.9"], ["2.0.0", "1.99.99"]]) {
  test(`${next} never replaces ${live}`, async (t) => {
    const s = shop(t, { live, next });
    await assert.rejects(s.publish(s.next), /newer or ambiguous live version/);
    assert.deepEqual(s.writes, []);
    lives(s, live);
  });
}

test("a version that is live is never given other contents", async (t) => {
  const s = shop(t);
  await assert.rejects(s.publish(s.plan("1.0.0", "another program under the same number")), /immutable R2 version differs/);
  s.bucket.delete("app/1.0.0/app.exe");
  await assert.rejects(s.publish(s.plan("1.0.0", "another program under the same number")), /live version has different objects/);
  assert.deepEqual(s.writes, []);
});

test("an upload that fails half way leaves the last good release", async (t) => {
  for (const nth of [1, 2, 3]) {
    const s = shop(t);
    let n = 0;
    const write = async (object, artifact, expected) => {
      if (++n === nth) throw new Error("the line is down");
      return s.store.write(object, artifact, expected);
    };
    await assert.rejects(s.publish(s.next, { write }), /the line is down/, `write ${nth}`);
    lives(s, "1.0.0");
    await s.publish(s.next); // and the same release, with the same number, goes out when the line is back
    lives(s, "1.0.1");
  }
});

test("a byte that changed on its way is noticed before anybody is told of the release", async (t) => {
  const s = shop(t);
  const write = async (object, artifact, expected) => {
    await s.store.write(object, artifact, expected);
    if (object.key === "app/current/app.exe" && artifact.sha256 === s.next.objects[1].sha256) s.bucket.set(object.key, Buffer.from("the program 1.0.X"));
  };
  let asked = false; // before anybody is told of the release
  await assert.rejects(s.publish(s.next, { write, register: async () => { asked = true; } }), /unverified upload|another writer changed app\/current\/app.exe during rollback/);
  assert.equal(asked, false);
  assert.equal(JSON.parse(readFileSync(path.join(s.dir, "locks", "app-win-patch.json"))).phase, "restore"); // the next run begins by putting things right
  assert.equal(s.feed[0].latest.version, "1.0.0");
  assert.notEqual(s.text("app/current/app.exe"), "the program 1.0.1");
});

test("a registration that is refused takes the files back; one the service took is settled by the feed", async (t) => {
  const refused = shop(t);
  await assert.rejects(refused.publish(refused.next, { register: async () => { throw Object.assign(new Error("not allowed"), { status: 403 }); } }), /not allowed/);
  lives(refused, "1.0.0");
  await refused.publish(refused.next);
  lives(refused, "1.0.1");
  const silent = shop(t); // the service took it, and the answer was lost: undoing it would leave a live version without its files
  const register = async (body) => { await silent.store.register(body); throw Object.assign(new Error("no answer"), { status: 502 }); };
  await silent.publish(silent.next, { register }, { sleep: async () => {} });
  lives(silent, "1.0.1");
  await silent.publish(silent.next);
  lives(silent, "1.0.1");
});

test("without an answer and with the feed unchanged the last good release is back, and the next run finishes", async (t) => {
  const s = shop(t), quick = { sleep: async () => {} };
  await assert.rejects(s.publish(s.next, { register: async () => { throw Object.assign(new Error("no answer"), { status: 502 }); } }, quick), /no answer/);
  lives(s, "1.0.0");
  await assert.rejects(s.publish(s.next, { register: async () => { throw Object.assign(new Error("not allowed"), { status: 403 }); } }, quick), /not allowed/);
  lives(s, "1.0.0");
  await s.publish(s.next, {}, quick);
  lives(s, "1.0.1");
});

test("a run that was cut off is put right by the next one", async (t) => {
  const s = shop(t);
  let cut = false;
  const write = async (object, artifact, expected) => {
    if (object.key === "app/current/app.sig") { cut = true; throw new Error("power cut"); }
    return s.store.write(object, artifact, expected);
  };
  const feed = async () => { if (cut) throw new Error("power cut"); return s.store.feed(); }; // so that nothing could be put back either
  await assert.rejects(s.publish(s.next, { write, feed }), /power cut/);
  assert.equal(s.text("app/current/app.exe"), "the program 1.0.1");
  await assert.rejects(s.publish(s.next), /previous restoration finished, retry/);
  lives(s, "1.0.0");
  await s.publish(s.next);
  lives(s, "1.0.1");
});

test("what somebody else wrote meanwhile is not overwritten", async (t) => {
  const s = shop(t);
  const write = async (object, artifact, expected) => {
    await s.store.write(object, artifact, expected);
    if (object.key === "app/1.0.1/app.exe") { s.bucket.set("app/current/app.sig", Buffer.from("somebody else's")); }
  };
  await assert.rejects(s.publish(s.next, { write }), /another writer changed app\/current\/app.sig|precondition failed/);
  assert.equal(s.text("app/current/app.sig"), "somebody else's");
  assert.equal(s.feed[0].latest.version, "1.0.0");
});

test("what customers download must be what was sealed", async (t) => {
  const s = shop(t);
  await assert.rejects(s.publish(s.next, { publicRead: async () => evidence(Buffer.from("an old copy")) }), /public download differs/);
});

test("a trial writes nothing", async (t) => {
  const s = shop(t);
  await s.publish(s.next, {}, { dryRun: true });
  assert.deepEqual(s.writes, []);
  lives(s, "1.0.0");
});

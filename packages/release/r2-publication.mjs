import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { acquireFileLock } from "./ios-lock.mjs";
import { digestBytes, verifyArtifactFile } from "./publication-artifacts.mjs";

const same = (a, b) => a === b || Boolean(a && b && a.sha256 === b.sha256 && a.sizeBytes === b.sizeBytes);
const digest = (value) => digestBytes(JSON.stringify(value));
const assert = (ok, message) => { if (!ok) throw new Error(message); };
const read = (file) => existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : null;

function save(file, value) {
  mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  const temp = file + "." + randomUUID();
  writeFileSync(temp, JSON.stringify(value, null, 2) + "\n", { flag: "wx", mode: 0o600, flush: true });
  renameSync(temp, file);
}

function checkFeed(plan, feed) {
  if (!plan.body) return true;
  const { platforms } = plan.body.manifest;
  const targets = Object.keys(platforms);
  assert(Array.isArray(feed) && feed.length === targets.length && targets.every((t) => feed.some((x) => x.target === t)), "incomplete platform read-back");
  return feed.every(({ target, status, latest }) => {
    if (status[plan.tier + "Version"] !== plan.version) return false;
    if (plan.tier === "update") return !latest || latest.tier === "patch";
    const served = latest?.platforms?.[target];
    return latest?.tier === "patch" && latest.version === plan.version && served?.url === platforms[target].url && served.signature === platforms[target].signature;
  });
}

function checkVersion(plan, feed) {
  // Replacing current/ with an older version would also change the bytes
  // downloaded by clients still receiving the newer manifest.
  const parts = (v) => String(v).split(/[-+]/)[0].split(".").map(Number);
  for (const { status, latest } of feed) {
    for (const current of [status[plan.tier + "Version"], plan.tier === "patch" && latest?.version]) {
      if (!current || current === plan.version) continue;
      const a = parts(current), b = parts(plan.version);
      assert(a.length === 3 && a.every(Number.isSafeInteger), "unrecognized live version");
      const differing = a.findIndex((n, i) => n !== b[i]);
      assert(differing >= 0 && a[differing] < b[differing], "refusing to replace a newer or ambiguous live version " + current);
    }
  }
}

// The update version is public, but its manifest is private. Only the patch
// feed returns client URLs and signatures to an anonymous request.
function channelState(plan, feed) {
  return digest(feed.map(({ target, status, latest }) => ({
    target, version: status[plan.tier + "Version"],
    ...(plan.tier === "patch" && { latest }),
  })));
}

async function verifyPublished(plan, store) {
  for (const object of plan.objects) {
    assert(same(object, await store.read(object)), "R2 changed during publication: " + object.key);
    if (plan.tier === "patch") assert(same(object, await store.publicRead(object)), "public download differs from the seal: " + object.key);
  }
  const feed = await store.feed();
  assert(checkFeed(plan, feed), "publication has not yet been confirmed by the customer feed");
  return feed;
}

// Only put back our own writes. Never delete a newly created key on a guess,
// overwrite a third-party value, or undo a possibly committed registration.
async function restore(plan, store, journal, folder) {
  for (let i = plan.objects.length - 1; i >= 0; --i) {
    const object = plan.objects[i];
    const before = journal.before[i];
    if (!before || same(before, object)) continue;
    const current = await store.read(object);
    if (same(before, current)) continue;
    assert(same(current, object), "another writer changed " + object.key + " during rollback");
    const backup = verifyArtifactFile(path.join(folder, String(i)), before);
    await store.write(object, backup, current);
    assert(same(before, await store.read(object)), "unverified restoration of " + object.key);
  }
}

export async function publishR2(plan, { store, stateDir, lockDir, releaseId, sealSha256, dryRun = false }) {
  const { app, platform, tier, bucket, version, body } = plan;
  const objects = plan.objects.map(({ key, sha256, sizeBytes, immutable }) => ({ key, sha256, sizeBytes, immutable }));
  const identity = { provider: "r2", app, platform, tier, bucket, version, releaseId, sealSha256, objects, route: plan.route };
  const id = digest({ ...identity, registration: body && { ...body, manifest: { ...body.manifest, pub_date: undefined } } });
  const receipt = path.join(stateDir, `verified-${tier}-r2.json`);
  const lane = path.join(lockDir, `${app}-${platform}-${tier}`);
  const journalFile = lane + ".json";
  const lock = dryRun ? null : acquireFileLock(lane + ".lock", "R2 publication");
  try {
    let journal = read(journalFile);
    if (journal) {
      assert(journal.id === id && journal.schema === 1 && /^r2-[a-zA-Z0-9]{6}$/.test(journal.backup) && journal.before?.length === objects.length,
        "another or invalid R2 operation is pending at " + journalFile);
      if (body) body.manifest.pub_date = journal.pubDate;
    }
    const feed = await store.feed();
    checkVersion(plan, feed);
    const matches = checkFeed(plan, feed);
    const current = [];
    for (const object of plan.objects) {
      const found = await store.read(object);
      if (found && object.immutable && !same(found, object)) throw new Error("immutable R2 version differs: " + object.key);
      current.push(found);
    }
    const identical = current.every((value, i) => same(value, objects[i]));
    const previous = read(receipt);
    if (previous?.id && previous.id !== id) throw new Error("local publication record names a different seal or route");
    const sameVersion = feed.some(({ status, latest }) => status[tier + "Version"] === version || (tier === "patch" && latest?.version === version));
    if (sameVersion && (!identical || !matches)) throw new Error("live version has different objects or registration, refusing to trust or overwrite them");
    if (journal && !sameVersion && journal.channel !== channelState(plan, feed)) throw new Error("live registration changed during publication");
    const active = matches && identical && (tier === "patch" || (previous?.id === id && previous.registrationId));
    if (dryRun) {
      if (active) await verifyPublished(plan, store);
      return { status: active ? "already-verified" : journal ? "would-resume" : "would-publish", ...identity, current, registered: matches };
    }
    const record = (verifiedFeed, registrationId) => {
      save(receipt, { schema: 1, ...identity, id, registrationId, verifiedAt: new Date().toISOString(),
        feed: verifiedFeed.map(({ target, status, latest }) => ({ target, status, anonymousManifestSha256: digest(latest) })) });
      if (journal) rmSync(journalFile);
      return { ...identity, status: active ? "already-verified" : "verified" };
    };
    if (active) return record(await verifyPublished(plan, store), previous?.id === id ? previous.registrationId : journal?.registrationId);
    if (!journal) {
      mkdirSync(stateDir, { recursive: true, mode: 0o700 });
      const folder = mkdtempSync(path.join(stateDir, "r2-"));
      const before = [];
      for (const [i, object] of plan.objects.entries()) {
        const snapshot = await store.read(object, path.join(folder, String(i)));
        assert(same(snapshot, current[i]), "R2 changed during backup: " + object.key);
        if (snapshot) verifyArtifactFile(path.join(folder, String(i)), snapshot);
        before.push(snapshot);
      }
      journal = { schema: 1, ...identity, id, before, channel: channelState(plan, feed), backup: path.basename(folder), phase: "upload", pubDate: body?.manifest.pub_date };
      save(journalFile, journal);
    }
    const folder = path.join(stateDir, journal.backup);
    const rollback = async () => {
      journal.phase = "restore";
      save(journalFile, journal);
      assert(channelState(plan, await store.feed()) === journal.channel, "registration changed during rollback, leaving remote objects untouched");
      await restore(plan, store, journal, folder);
      journal.phase = "upload";
      save(journalFile, journal);
    };
    if (journal.phase === "restore") {
      await rollback();
      throw new Error("previous restoration finished, retry the selected release");
    }
    if (journal.phase === "upload") {
      try {
        for (const [i, object] of plan.objects.entries()) {
          const before = journal.before[i];
          if (before) verifyArtifactFile(path.join(folder, String(i)), before);
          if (same(current[i], object)) continue;
          assert(same(before, current[i]), "another writer changed " + object.key);
          await store.write(object, object.artifact, current[i]);
        }
        for (const object of plan.objects) assert(same(object, await store.read(object)), "unverified upload: " + object.key);
      } catch (error) {
        await rollback();
        throw error;
      }
      journal.phase = body ? "register" : "verify";
      save(journalFile, journal);
    }
    if (body && journal.phase === "register") {
      for (const object of plan.objects) assert(same(object, await store.read(object)), "registration refused after object drift: " + object.key);
      // The service upserts this exact (app, channel, platform, version).
      // Persist uncertainty before POST so a crash cannot turn into a rollback.
      const uncertain = journal.sent === true;
      if (!uncertain) assert(channelState(plan, await store.feed()) === journal.channel, "registration changed before commit");
      journal.sent = true;
      save(journalFile, journal);
      try { journal.registrationId = await store.register(body); }
      catch (error) {
        if (!uncertain && [400, 401, 403, 404, 422].includes(error.status)) {
          journal.sent = false;
          await rollback();
        }
        throw error;
      }
      journal.phase = "verify";
      save(journalFile, journal);
    }
    assert(journal.phase === "verify" && (!body || journal.registrationId), "invalid publication journal");
    return record(await verifyPublished(plan, store), journal.registrationId);
  } finally { lock?.release(); }
}

import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { acquireFileLock } from "./ios-lock.mjs";
import { digestBytes, verifyArtifactFile } from "./publication-artifacts.mjs";
import { assertSameCommitAsOtherSystem } from "./github-upload-gate.mjs";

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

export const REGISTER_TRIES = 3;
// The pause before each late look at the feed, after an answer that did not come: a registration may still be made by then.
export const LATE_LOOK_MS = 30000;
const REGISTER_PAUSE_MS = 2000;
const DEFINITE_REJECTIONS = [400, 401, 403, 404, 422];
const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// The other system's commit must be the commit this system was made from. The other system's object on the store is read by HEAD
// (store.otherCommit). A different commit is refused, naming both; no commit on the store (an older release) or a failed read is
// a warning, never a refusal.
export async function checkOtherSystemCommit({ store, commit, platform, version, warn }) {
  let other;
  try { other = await store.otherCommit({ version, platform }); }
  catch (error) { warn(`warning: the other system's commit on the store could not be read (${error.message}); not checked`); return { checked: false }; }
  if (!other.commit) { warn(`warning: ${other.reason}; the commit is not checked`); return { checked: false }; }
  return assertSameCommitAsOtherSystem({ commit, platform, version, stored: { commit: other.commit } });
}

export async function publishR2(plan, { store, stateDir, lockDir, releaseId, sealSha256, commit = null, dryRun = false, sleep = defaultSleep, pauseMs = REGISTER_PAUSE_MS, warn = (line) => console.warn(line) }) {
  const { app, platform, tier, bucket, version, body } = plan;
  const objects = plan.objects.map(({ key, sha256, sizeBytes, immutable }) => ({ key, sha256, sizeBytes, immutable }));
  // Mac and Windows of one version come from one commit: the store's record of this version is read before anything is written.
  if (commit && !dryRun) await checkOtherSystemCommit({ store, commit, platform, version, warn });
  const identity = { provider: "r2", app, platform, tier, bucket, version, releaseId, sealSha256, ...(commit ? { commit } : {}), objects, route: plan.route };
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
    // A journal of this same release may find the feed on the new version with the old objects: resuming it puts them back.
    if (sameVersion && (!identical || !matches) && !journal) throw new Error("live version has different objects or registration, refusing to trust or overwrite them");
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
      return { ...identity, status: active ? "already-verified" : "verified", ...(journal?.lateRegistration && { lateRegistration: true, note: "the registration arrived after the rollback; the new objects were put back" }) };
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
      // A failed answer is settled by the customer feed: if it names this version, the registration was made. Otherwise the
      // upsert is sent again, up to REGISTER_TRIES. A definite rejection, or no try left, restores the replaced objects.
      const resume = `right-release publish-update --release ${releaseId} --platform ${plan.platform} --tier ${tier}`;
      // The feed is read, never guessed: an answer that did not come is settled by the feed, not by a second send alone.
      const readFeed = async (error, after) => {
        try { return await store.feed(); }
        catch (readError) {
          throw new Error(`registration of ${version} gave no answer (${error.message}) and the customer feed cannot be read (${readError.message})${after ? " after the objects were restored. The journal is kept" : ". Nothing was changed and the journal is kept"}. Until the same command is run again, users may have no working update. Run: ${resume}`);
        }
      };
      const putNewObjects = async () => {
        try {
          for (const [i, object] of plan.objects.entries()) {
            const found = await store.read(object);
            if (same(found, object)) continue;
            assert(same(found, journal.before[i]), "another writer changed " + object.key + " after the rollback");
            await store.write(object, object.artifact, found);
          }
          for (const object of plan.objects) assert(same(object, await store.read(object)), "unverified restoration of " + object.key);
        } catch (error) {
          throw new Error(`the registration of ${version} arrived after the rollback, but the new objects could not be put back (${error.message}). Users whose feed names ${version} get the previous files and their update check fails until: ${resume}. The journal is kept.`);
        }
      };
      for (let attempt = 1; !journal.registrationId && !journal.settledByFeed; attempt += 1) {
        try { journal.registrationId = await store.register(body); }
        catch (error) {
          const feedNow = await readFeed(error, false);
          if (checkFeed(plan, feedNow)) { journal.settledByFeed = true; break; }
          if (DEFINITE_REJECTIONS.includes(error.status)) {
            journal.sent = false;
            await rollback();
            throw new Error(`registration of ${version} was rejected (${error.message}); the feed still names the previous version, so the replaced objects were restored. Run ${resume} to publish again.`);
          }
          if (attempt < REGISTER_TRIES) { await sleep(pauseMs * attempt); continue; }
          // No definite answer after the last try: the service may still make the registration a little later.
          await sleep(LATE_LOOK_MS);
          if (checkFeed(plan, await readFeed(error, false))) { journal.settledByFeed = true; break; }
          await rollback();
          await sleep(LATE_LOOK_MS);
          if (checkFeed(plan, await readFeed(error, true))) {
            // The registration may have been made by a POST already sent: a resumed run must not expect the channel it had before.
            journal.lateRegistration = true;
            journal.settledByFeed = true;
            journal.sent = true;
            save(journalFile, journal);
            await putNewObjects();
            break;
          }
          throw new Error(`registration of ${version} gave no answer after ${REGISTER_TRIES} tries and two looks ${LATE_LOOK_MS / 1000} s apart (${error.message}); the feed still names the previous version, so the replaced objects were restored. Run ${resume} to publish again.`);
        }
      }
      journal.phase = "verify";
      save(journalFile, journal);
    }
    assert(journal.phase === "verify" && (!body || journal.registrationId || journal.settledByFeed), "invalid publication journal");
    return record(await verifyPublished(plan, store), journal.registrationId ?? null);
  } finally { lock?.release(); }
}

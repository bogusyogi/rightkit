import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { checkOtherSystemCommit, publishR2 } from "./r2-publication.mjs";
import { publicationStore } from "./r2-publication-store.mjs";
import { putObject, signRequest } from "./r2-s3-multipart.mjs";

const COMMIT_MAC = "a".repeat(40);
const COMMIT_WIN = "b".repeat(40);
const CREDENTIALS = { accessKeyId: "AKTEST", secretAccessKey: "SECRETTEST" };

// A stand-in for the R2 endpoint: it records each request and answers the listing and the HEAD of one other-system object.
function standInFetch({ listing, headers = {} }) {
  const requests = [];
  const fetchImpl = async (url, init) => {
    requests.push({ url: new URL(url), method: init.method, headers: init.headers });
    if (init.method === "GET") return new Response(listing, { status: 200 });
    if (init.method === "HEAD") return new Response(null, { status: 200, headers });
    return new Response("", { status: 200, headers: { etag: '"e"' } });
  };
  return { fetchImpl, requests };
}

const listingOf = (key) => `<?xml version="1.0"?><ListBucketResult><Contents><Key>${key}</Key></Contents></ListBucketResult>`;

test("the other system's commit is compared: the same commit passes, another commit is refused naming both", async () => {
  const warnings = [];
  const warn = (line) => warnings.push(line);
  const store = (other) => ({ otherCommit: async () => other });
  assert.equal((await checkOtherSystemCommit({ store: store({ commit: COMMIT_MAC, key: "k" }), commit: COMMIT_MAC, platform: "win", version: "1.2.3", warn })).checked, true);
  await assert.rejects(
    checkOtherSystemCommit({ store: store({ commit: COMMIT_MAC, key: "k" }), commit: COMMIT_WIN, platform: "win", version: "1.2.3", warn }),
    (error) => error.message.includes(COMMIT_WIN) && error.message.includes(COMMIT_MAC),
  );
  assert.deepEqual(warnings, []);
});

test("no commit on the store, or a failed read, is a warning and never a refusal", async () => {
  const warnings = [];
  const warn = (line) => warnings.push(line);
  const missing = { otherCommit: async () => ({ commit: null, reason: "no object of the other system is on the store for 1.2.3" }) };
  const failing = { otherCommit: async () => { throw new Error("HEAD request failed (HTTP 403)"); } };
  assert.equal((await checkOtherSystemCommit({ store: missing, commit: COMMIT_WIN, platform: "win", version: "1.2.3", warn })).checked, false);
  assert.equal((await checkOtherSystemCommit({ store: failing, commit: COMMIT_WIN, platform: "win", version: "1.2.3", warn })).checked, false);
  assert.equal(warnings.length, 2);
  assert.ok(warnings.every((line) => line.startsWith("warning:")));
});

test("a second system from another commit is refused before anything is written to the store", async (t) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-r2-commit-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const untouched = () => { throw new Error("the store must not be written"); };
  const store = { otherCommit: async () => ({ commit: COMMIT_MAC, key: "demo/installers/mac/versions/1.2.3/demo.dmg" }), read: untouched, write: untouched, register: untouched, publicRead: untouched };
  const plan = { app: "demo", platform: "win", tier: "patch", bucket: "rightapps-downloads", version: "1.2.3", body: null, objects: [], route: "x" };
  await assert.rejects(
    publishR2(plan, { store, stateDir: dir, lockDir: dir, releaseId: `demo-1.2.3-${COMMIT_WIN.slice(0, 8)}`, sealSha256: "0".repeat(64), commit: COMMIT_WIN, warn: () => {} }),
    (error) => error.message.includes(COMMIT_WIN) && error.message.includes(COMMIT_MAC),
  );
});

test("the store reads the other system's object of the same version by HEAD, and names no commit for an older one", async () => {
  const plan = { app: "demo", tier: "patch", bucket: "rightapps-downloads", objects: [], route: "x" };
  const key = "demo/installers/windows/versions/1.2.3/demo-setup.exe";
  const found = standInFetch({ listing: listingOf(key), headers: { "x-amz-meta-commit": COMMIT_MAC } });
  const store = publicationStore(plan, { dryRun: false, credentials: CREDENTIALS, releaseToken: null, fetchImpl: found.fetchImpl, commit: COMMIT_WIN });
  assert.deepEqual(await store.otherCommit({ version: "1.2.3", platform: "mac" }), { commit: COMMIT_MAC, key });
  assert.equal(found.requests[0].url.searchParams.get("prefix"), "demo/installers/windows/versions/1.2.3/");
  assert.equal(found.requests[1].method, "HEAD");
  assert.equal(found.requests[1].url.pathname, `/rightapps-downloads/${key}`);

  const older = standInFetch({ listing: listingOf(key), headers: {} });
  const olderStore = publicationStore(plan, { dryRun: false, credentials: CREDENTIALS, releaseToken: null, fetchImpl: older.fetchImpl });
  assert.equal((await olderStore.otherCommit({ version: "1.2.3", platform: "mac" })).commit, null);

  const none = standInFetch({ listing: "<ListBucketResult></ListBucketResult>" });
  const noneStore = publicationStore(plan, { dryRun: false, credentials: CREDENTIALS, releaseToken: null, fetchImpl: none.fetchImpl });
  assert.equal((await noneStore.otherCommit({ version: "1.2.3", platform: "mac" })).commit, null);
  assert.equal(none.requests.length, 1, "no object, so no HEAD");
});

test("the commit header is sent on a single put and is part of the signature", async (t) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-r2-put-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const body = Buffer.from("installer bytes");
  const sha256 = createHash("sha256").update(body).digest("hex");
  const seen = [];
  const fetchImpl = async (url, init) => { seen.push({ url, init }); return new Response("", { status: 200, headers: { etag: '"e"' } }); };
  await putObject({ body, evidence: { sha256, sizeBytes: body.length }, bucket: "rightapps-downloads", key: "demo/installers/mac/versions/1.2.3/demo.dmg", credentials: CREDENTIALS, fetchImpl, sleep: async () => {}, metadata: { "x-amz-meta-commit": COMMIT_MAC } });
  const headers = seen[0].init.headers;
  assert.equal(headers["x-amz-meta-commit"], COMMIT_MAC);
  assert.match(headers.authorization, /SignedHeaders=[^,]*x-amz-meta-commit/);
});

test("the signed request covers the commit header: the signature matches an independent SigV4 computation", () => {
  const now = new Date("2026-12-26T10:00:00Z");
  const signed = signRequest({ method: "PUT", host: "acct.r2.cloudflarestorage.com", pathname: "/bucket/demo.dmg", payloadHash: "UNSIGNED-PAYLOAD", credentials: CREDENTIALS, now, headers: { "x-amz-meta-commit": COMMIT_MAC } });
  // The canonical request, written out by hand: lower-case names, sorted, then the signed names and the payload hash.
  const canonical = [
    "PUT", "/bucket/demo.dmg", "",
    "host:acct.r2.cloudflarestorage.com", "x-amz-content-sha256:UNSIGNED-PAYLOAD", "x-amz-date:20261226T100000Z", `x-amz-meta-commit:${COMMIT_MAC}`, "",
    "host;x-amz-content-sha256;x-amz-date;x-amz-meta-commit", "UNSIGNED-PAYLOAD",
  ].join("\n");
  const hmac = (key, data) => createHmac("sha256", key).update(data).digest();
  let key = hmac(`AWS4${CREDENTIALS.secretAccessKey}`, "20261226");
  for (const part of ["auto", "s3", "aws4_request"]) key = hmac(key, part);
  const stringToSign = ["AWS4-HMAC-SHA256", "20261226T100000Z", "20261226/auto/s3/aws4_request", createHash("sha256").update(canonical).digest("hex")].join("\n");
  const signature = createHmac("sha256", key).update(stringToSign).digest("hex");
  assert.match(signed.authorization, new RegExp(`SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-meta-commit,`));
  assert.ok(signed.authorization.endsWith(`Signature=${signature}`));
  assert.equal(signed["x-amz-meta-commit"], COMMIT_MAC);
});

test("a receipt written before the commit was in the identity still matches on a dry run, and names another seal when it differs", async (t) => {
  const { digestBytes } = await import("./publication-artifacts.mjs");
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-r2-receipt-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const plan = { app: "demo", platform: "win", tier: "patch", bucket: "rightapps-downloads", version: "0.1.275", body: null, objects: [], route: "x" };
  const releaseId = `demo-0.1.275-${COMMIT_WIN.slice(0, 8)}`;
  const sealSha256 = "0".repeat(64);
  // The identity as the earlier tool wrote it: no commit, and the registration of a release with no body.
  const oldId = digestBytes(JSON.stringify({ provider: "r2", app: "demo", platform: "win", tier: "patch", bucket: "rightapps-downloads", version: "0.1.275", releaseId, sealSha256, objects: [], route: "x", registration: null }));
  const store = { feed: async () => [], read: async () => null, write: () => { throw new Error("dry run writes nothing"); }, register: () => { throw new Error("dry run registers nothing"); }, publicRead: async () => null };
  writeFileSync(path.join(dir, "verified-patch-r2.json"), JSON.stringify({ id: oldId }));
  const dryRun = (id) => { writeFileSync(path.join(dir, "verified-patch-r2.json"), JSON.stringify({ id })); return publishR2(plan, { store, stateDir: dir, lockDir: dir, releaseId, sealSha256, commit: COMMIT_WIN, dryRun: true, warn: () => {} }); };
  const result = await dryRun(oldId).catch((error) => error);
  assert.doesNotMatch(String(result?.message ?? ""), /different seal or route/, "the old receipt matches");
  const other = await dryRun("f".repeat(64)).catch((error) => error);
  assert.match(String(other?.message ?? ""), /different seal or route/, "a receipt of another identity is still refused");
});

test("the other system is read in the tier's own bucket and area: patch under installers/, update under updates/", async () => {
  for (const [tier, bucket, area] of [["patch", "rightapps-downloads", "installers"], ["update", "rightapps-updates", "updates"]]) {
    const key = `demo/${area}/windows/versions/1.2.3/demo-setup.exe`;
    const found = standInFetch({ listing: listingOf(key), headers: { "x-amz-meta-commit": COMMIT_MAC } });
    const store = publicationStore({ app: "demo", tier, bucket, objects: [], route: "x" }, { dryRun: false, credentials: CREDENTIALS, releaseToken: null, fetchImpl: found.fetchImpl, commit: COMMIT_WIN });
    assert.deepEqual(await store.otherCommit({ version: "1.2.3", platform: "mac" }), { commit: COMMIT_MAC, key }, tier);
    assert.equal(found.requests[0].url.searchParams.get("prefix"), `demo/${area}/windows/versions/1.2.3/`, tier);
    assert.equal(found.requests[1].url.pathname, `/${bucket}/${key}`, tier);
  }
});

import { createHash } from "node:crypto";
import { open } from "node:fs/promises";
import { assertArtifactUnchanged, readVerifiedArtifact } from "./publication-artifacts.mjs";
import { assertNoPrivateDevEntry } from "./qa-control-scan.mjs";
import { resolveCloudflareApiToken } from "./protected-credentials.mjs";
import { loadReleaseToken } from "./release-token.mjs";
import { registerRightAppsRelease } from "./rightapps-register.mjs";
import { deriveR2S3Credentials, getObject, headObjectMetadata, listKeysUnder, putObject, uploadMultipart, R2_ACCOUNT_ID, R2_MULTIPART_THRESHOLD_BYTES } from "./r2-s3-multipart.mjs";

// The store folder of each desktop platform name (the same map as the preflight store probe).
export const STORE_FOLDERS = Object.freeze({ mac: "mac", win: "windows" });
// Where each tier's objects live (the same rule as planR2Publication): patch in the downloads bucket under installers/, update in the
// updates bucket under updates/.
export const TIER_BUCKET = Object.freeze({ patch: "rightapps-downloads", update: "rightapps-updates" });
export function storeArea(tier) {
  if (!TIER_BUCKET[tier]) throw new Error("no store area for tier " + tier);
  return tier === "patch" ? "installers" : "updates";
}
// The user metadata every object of a desktop release carries: the full commit the release was made from.
export const COMMIT_METADATA = "x-amz-meta-commit";
import { RIGHT_SUITE_API_ORIGIN, RIGHT_SUITE_PUBLIC_INSTALLER_BASE, RIGHT_SUITE_GATED_ARTIFACT_HOST } from "./suite-api.generated.mjs";

export function assertPublicationDestinations(env = process.env) {
  for (const [key, expected] of Object.entries({
    RIGHTAPPS_API_URL: RIGHT_SUITE_API_ORIGIN,
    RIGHTAPPS_PUBLIC_DOWNLOAD_BASE: RIGHT_SUITE_PUBLIC_INSTALLER_BASE,
    RIGHTAPPS_UPDATE_DOWNLOAD_BASE: "https://" + RIGHT_SUITE_GATED_ARTIFACT_HOST,
    RIGHTAPPS_STORE_SLUG: "rightsites",
    CLOUDFLARE_ACCOUNT_ID: R2_ACCOUNT_ID,
  })) {
    if (env[key] && env[key] !== expected) throw new Error(key + " conflicts with the configured suite publication destination");
  }
}

// Preserve old bytes as they are read. A partial download is never an eligible backup.
async function readBody(response, file) {
  if (!response?.body || response.status !== 200) throw new Error("release object is unreadable");
  const hash = createHash("sha256");
  let sizeBytes = 0;
  const output = file ? await open(file, "wx", 0o600) : null;
  try {
    for await (const piece of response.body) {
      if (output) await output.writeFile(piece);
      hash.update(piece);
      sizeBytes += piece.byteLength;
    }
    await output?.sync();
  } finally { await output?.close(); }
  const expected = response.headers.get("content-length");
  if (expected !== null && !response.headers.get("content-encoding") && Number(expected) !== sizeBytes) throw new Error("incomplete object read-back");
  return { sha256: hash.digest("hex"), sizeBytes };
}

async function responseJson(fetchImpl, url, optional = false) {
  const response = await fetchImpl(url, { redirect: "error", cache: "no-store", signal: AbortSignal.timeout(30000) });
  if (response.status === 204 && optional) return null;
  if (response.status !== 200) throw new Error("release feed returned HTTP " + response.status);
  return response.json();
}

export async function readPublicationFeed({ app, body }, fetchImpl = fetch) {
  if (!body) return [];
  const base = `${RIGHT_SUITE_API_ORIGIN}/v1/apps/${app}/releases`;
  return Promise.all(Object.keys(body.manifest.platforms).map(async (target) => {
    const query = "?platform=" + encodeURIComponent(target);
    const status = await responseJson(fetchImpl, base + "/status.json" + query);
    if (status.schema !== 1 || status.platform !== body.platform || (status.appKey && status.appKey !== app)
      || !["patchVersion", "updateVersion"].every((field) => status[field] === null || typeof status[field] === "string")) throw new Error("invalid release status for " + target);
    const latest = await responseJson(fetchImpl, base + "/latest.json" + query, true);
    if (latest && (latest.tier !== "patch" || !latest.version || !latest.platforms?.[target]?.signature)) throw new Error("unexpected anonymous updater feed for " + target);
    return { target, status, latest };
  }));
}

export async function readPublicObject({ key }, fetchImpl = fetch) {
  const url = RIGHT_SUITE_PUBLIC_INSTALLER_BASE + "/" + key;
  return readBody(await fetchImpl(url, { redirect: "error", cache: "no-store", signal: AbortSignal.timeout(180000) }));
}

// CLI always opens the native transport. Isolated qualification supplies its
// own store to the transaction without changing a machine's publication hosts.
export async function openPublicationStore(plan, { dryRun = false, commit = null } = {}) {
  assertPublicationDestinations();
  const releaseToken = plan.body && !dryRun ? await loadReleaseToken() : null;
  const credentials = await deriveR2S3Credentials(resolveCloudflareApiToken());
  return publicationStore(plan, { dryRun, credentials, releaseToken, fetchImpl: fetch, commit });
}

export function publicationStore(plan, { dryRun, credentials, releaseToken, fetchImpl, commit = null }) {
  if (typeof fetchImpl !== "function") throw new Error("missing publication transport");
  const location = ({ bucket, key }) => {
    if (bucket !== plan.bucket || !plan.objects.some((item) => item.key === key)) throw new Error("object outside this publication");
    return { bucket, key, credentials, fetchImpl };
  };
  return {
    async read(object, backupFile) {
      const response = await getObject({ ...location(object), allowMissing: true });
      if (!response) return null;
      const etag = response.headers.get("etag");
      if (!etag || !/^"[^"]+"$/.test(etag)) throw new Error("R2 object has no strong ETag");
      return { ...await readBody(response, backupFile), etag };
    },
    async write(object, source, previous) {
      if (dryRun) throw new Error("dry run cannot write R2");
      assertNoPrivateDevEntry([source.bytes ?? source.file], "R2 publication");
      const conditions = previous ? { "if-match": previous.etag } : { "if-none-match": "*" };
      const metadata = commit ? { [COMMIT_METADATA]: commit } : {};
      const options = { ...location(object), conditions, evidence: source, metadata };
      if (source.sizeBytes >= R2_MULTIPART_THRESHOLD_BYTES) return uploadMultipart({ ...options, file: source.file });
      const body = source.bytes ? assertArtifactUnchanged(source) : readVerifiedArtifact(source.file, source).bytes;
      return putObject({ ...options, body });
    },
    feed: () => readPublicationFeed(plan, fetchImpl),
    // The commit one other system of this version was uploaded from: the first object under its versions/<version>/ prefix, read by
    // HEAD. Returns { commit, key } or { commit: null, reason } when there is nothing to compare with; a failed read throws.
    async otherCommit({ version, platform }) {
      const other = { mac: "win", win: "mac" }[platform];
      if (!other) throw new Error("no other desktop system for platform " + platform);
      const prefix = `${plan.app}/${storeArea(plan.tier)}/${STORE_FOLDERS[other]}/versions/${version}/`;
      const [key] = await listKeysUnder({ bucket: plan.bucket, prefix, credentials, fetchImpl });
      if (!key) return { commit: null, reason: `no object of the other system is on the store for ${version}` };
      const stored = await headObjectMetadata({ bucket: plan.bucket, key, credentials, fetchImpl, name: COMMIT_METADATA.slice("x-amz-meta-".length) });
      if (!stored) return { commit: null, reason: `the other system's object of ${version} names no commit (an older release)` };
      return { commit: stored, key };
    },
    publicRead: (object) => readPublicObject(object, fetchImpl),
    register: async (body) => {
      if (dryRun) throw new Error("dry run cannot register");
      const result = await registerRightAppsRelease(plan.route, body, { token: releaseToken, fetchImpl });
      if (typeof result?.id !== "string" || !result.id) throw new Error("registration response did not identify the installed release");
      return result.id;
    },
  };
}

#!/usr/bin/env node
// rightkit#1322 owner publication: upload the exact .crate archives the publish-owner job packaged and checked, byte for
// byte, through the same crates.io helpers upload.mjs uses (metadata from publish.mjs, reconciliation and rate-limit waits
// from upload.mjs). The archive's sha256 recorded before any check must still match before the token is used.
//
// A stopped run goes on. The registry's own version API decides whether a version is live and what it serves: the same
// checksum is done and nothing is sent, another checksum is refused. After an accepted upload the same API is read back
// (the index is a CDN copy that can keep an answer from before the upload, so it is not waited for). A 429 that names a time
// is waited out up to upload.mjs's limit. An upload whose answer was lost is asked about and never sent again blindly.
//
//   owner-upload.mjs <out-dir> <crate>...   (CARGO_REGISTRY_TOKEN in the environment)
//
// The registry is crates.io. No command line or environment names another address: those are refused.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { buildCrateUploadMetadata, readCargoMetadata } from "./publish.mjs";
import { CRATES_PUBLISH_URL, CRATES_RATE_LIMIT_MAX_WAITS, buildCratePublishBody, childEnv, cratesRetryAfterMs, parseCratesResponse, reconcileUnit, sha } from "./upload.mjs";

const spawn = (command, args, options = {}) => spawnSync(command, args, { ...options, env: childEnv(options.env ?? process.env) });

const OFFICIAL = "https://crates.io";
export const CRATES_API_URL = `${OFFICIAL}/api/v1/crates/`;
export const USER_AGENT = "rightkit-owner-approval";
// The version API is asked at most this often: one request, then a pause, so the planner and the wait stay within crates.io's rate.
export const API_GAP_MS = 1000;
const REGISTRY_ENV = "RK_CRATES_REGISTRY";
const LOST_CHECKS = 6;
const LOST_PAUSE_MS = 10_000;
// After an accepted upload the version API is looked at up to READBACK_LOOKS times, READBACK_PAUSE_MS apart (about two minutes).
const READBACK_LOOKS = 8;
const READBACK_PAUSE_MS = 15_000;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const defaultLog = (line) => process.stdout.write(`${line}\n`);
const packagedMetadata = (inner) => readCargoMetadata(inner, spawn, ["--manifest-path", path.join(inner, "Cargo.toml")]);

/** The official crates.io hosts (publish, API, index) pointed at `registry`. The official address maps to itself. */
const onRegistry = (registry, url) => url.replace(/^https:\/\/(?:index\.)?crates\.io/, registry.replace(/\/$/, ""));

/** The upload got no answer: the connection was cut or the body unreadable. The version may or may not be live. */
class LostAnswer extends Error {}

/** Sends `call` again after each 429 that names a time, as upload.mjs does, up to its limit. */
async function paced(ctx, label, call) {
  for (let waits = 0; ; waits += 1) {
    const { response, text } = await call();
    const wait = waits < CRATES_RATE_LIMIT_MAX_WAITS ? cratesRetryAfterMs(response.status, text) : null;
    if (wait === null) {
      if (response.status === 429) throw new Error(`${label}: crates.io still answers 429 after ${waits} waits; this run stops here, and a later run goes on from here`);
      return { response, text };
    }
    ctx.log(`${label}: crates.io rate limit, waiting ${Math.round(wait / 1000)} s as it asks, then going on (${waits + 1}/${CRATES_RATE_LIMIT_MAX_WAITS})`);
    await ctx.wait(wait);
  }
}

/** The checksum a 2xx version API answer serves for `unit`. Anything else that is not that version is refused. */
function servedChecksum(unit, status, text) {
  const label = `${unit.name}@${unit.version}`;
  let doc;
  try { doc = JSON.parse(text); } catch { doc = null; }
  if (status < 200 || status > 299 || typeof doc?.version?.checksum !== "string") throw new Error(`HTTP ${status} from the crates.io version API for ${label}; not read as a version`);
  if (doc.version.num !== unit.version) throw new Error(`crates.io's version API names ${doc.version.num} for ${label}; not read as that version`);
  // A yanked version is live but no release: it is not counted as done, and nothing is sent for it.
  if (doc.version.yanked === true) throw new Error(`${label} is live but yanked (checksum ${doc.version.checksum}); not counted as done, nothing sent`);
  return doc.version.checksum;
}

/** The registry's own answer for one version: null when absent, otherwise the checksum it serves. */
async function liveChecksum(ctx, unit) {
  const label = `${unit.name}@${unit.version}`;
  const { response, text } = await paced(ctx, label, async () => {
    const response = await ctx.fetchAt(`${CRATES_API_URL}${unit.name}/${unit.version}`, { headers: { accept: "application/json", "user-agent": USER_AGENT }, redirect: "error", signal: AbortSignal.timeout(30_000) });
    return { response, text: ctx.redact(await response.text()) };
  });
  if (response.status === 404) return null;
  return servedChecksum(unit, response.status, text);
}

/**
 * After an accepted upload the version API must show the version with the checked archive's checksum. A look that gets no
 * answer, a 404, a 429 without a time or a 5xx is waited out (a 429 for the time it names, as paced does) up to READBACK_LOOKS.
 */
async function readBackVersion(ctx, unit) {
  const label = `${unit.name}@${unit.version}`;
  let looks = 0;
  let waits = 0;
  while (looks < READBACK_LOOKS) {
    const { response, text } = await ctx.fetchAt(`${CRATES_API_URL}${unit.name}/${unit.version}`, { headers: { accept: "application/json", "user-agent": USER_AGENT }, redirect: "error", signal: AbortSignal.timeout(30_000) })
      .then(async (response) => ({ response, text: ctx.redact(await response.text()) }))
      .catch(() => ({ response: null, text: "" }));
    const status = response?.status ?? 0;
    const wait = waits < CRATES_RATE_LIMIT_MAX_WAITS ? cratesRetryAfterMs(status, text) : null;
    if (wait !== null) {
      waits += 1;
      ctx.log(`${label}: crates.io rate limit on the readback, waiting ${Math.round(wait / 1000)} s as it asks (${waits}/${CRATES_RATE_LIMIT_MAX_WAITS})`);
      await ctx.wait(wait);
      continue;
    }
    if (status === 200) {
      const checksum = servedChecksum(unit, status, text);
      if (checksum !== unit.sha256) throw new Error(`crates.io serves different bytes for ${label} after publishing (checksum ${checksum}, sealed ${unit.sha256}); inspect the registry`);
      return;
    }
    if (status !== 0 && status !== 404 && status !== 429 && status < 500) throw new Error(`HTTP ${status} from the crates.io version API for ${label}; not read as a version`);
    looks += 1;
    if (looks < READBACK_LOOKS) await ctx.wait(ctx.readbackPause);
  }
  throw new Error(`${label} is not on crates.io after publishing: the version API did not show it in ${READBACK_LOOKS} looks (about two minutes); check https://crates.io/crates/${unit.name}/${unit.version} and the publish run's answer before publishing again`);
}

function uploadBody(record, name, bytes, readMetadata) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-owner-"));
  const unpack = spawn("tar", ["-xzf", record.archive, "-C", scratch], { encoding: "utf8" });
  if (unpack.status !== 0) throw new Error(`${name}: cannot unpack ${record.archive}`);
  const inner = path.join(scratch, `${name}-${record.version}`);
  const pkg = readMetadata(inner).packages.find((p) => p.name === name && p.version === record.version);
  if (!pkg) throw new Error(`${name}: packaged Cargo.toml does not describe ${name}@${record.version}`);
  const readme = pkg.readme ? fs.readFileSync(path.join(inner, pkg.readme), "utf8") : null;
  return buildCratePublishBody(JSON.stringify(buildCrateUploadMetadata(pkg, readme)), bytes);
}

/** After a lost answer: ask the registry, up to LOST_CHECKS times, and never send the upload again. */
async function afterLostAnswer(ctx, unit, lost) {
  const label = `${unit.name}@${unit.version}`;
  for (let check = 1; check <= LOST_CHECKS; check += 1) {
    const live = await liveChecksum(ctx, unit);
    if (live !== null) {
      if (live !== unit.sha256) throw new Error(`crates.io already serves different bytes for ${label} (checksum ${live}, packed file ${unit.sha256}); refusing to publish`);
      ctx.log(`${label}: ${lost.message}; the registry shows it live with the same checksum, counted as published`);
      return "published-after-lost-answer";
    }
    if (check < LOST_CHECKS) await ctx.wait(LOST_PAUSE_MS);
  }
  throw new Error(`${label}: the upload got no answer (${lost.message}) and the registry does not show it live after ${LOST_CHECKS} checks; nothing sent again, a later run decides`);
}

async function ownerUploadOne(ctx, outDir, name, readMetadata) {
  const record = JSON.parse(fs.readFileSync(path.join(outDir, `${name}.json`), "utf8"));
  const bytes = fs.readFileSync(record.archive);
  if (sha("sha256", bytes) !== record.sha256) throw new Error(`${name}: archive changed since it was packaged and checked`);
  const unit = { name, version: record.version, sha256: record.sha256 };
  const label = `${name}@${record.version}`;
  const live = await liveChecksum(ctx, unit);
  if (live !== null) {
    if (live !== unit.sha256) throw new Error(`crates.io already serves different bytes for ${label} (checksum ${live}, packed file ${unit.sha256}); refusing to publish`);
    ctx.log(`${label} is already live with the same checksum ${unit.sha256}; nothing sent`);
    return { name, version: record.version, outcome: "already-live" };
  }
  if ((await reconcileUnit({ registry: "crates", unit, fetchImpl: ctx.fetchAt })) !== "absent") throw new Error(`the crates.io index lists ${label} but the version API does not; inspect the registry`);
  const body = uploadBody(record, name, bytes, readMetadata);
  let outcome = "published";
  try {
    // The token is passed to this one HTTP call. redirect: "error" keeps it from following a redirect elsewhere.
    const { response, text } = await paced(ctx, label, async () => {
      try {
        const response = await ctx.fetchAt(CRATES_PUBLISH_URL, { method: "PUT", headers: { authorization: ctx.token, accept: "application/json", "content-type": "application/octet-stream", "user-agent": USER_AGENT }, body, redirect: "error", signal: AbortSignal.timeout(300_000) });
        return { response, text: ctx.redact(await response.text()) };
      } catch (cause) {
        throw new LostAnswer(ctx.redact(cause?.message ?? String(cause)));
      }
    });
    const answer = parseCratesResponse(text);
    if (response.ok && answer.unreadable) throw new LostAnswer("crates.io's answer could not be read");
    if (!response.ok || answer.errors.length || answer.unreadable) throw new Error(`crates.io refused ${label}: HTTP ${response.status} ${answer.errors.join("; ").slice(0, 600)}`);
    if (answer.warnings.length) ctx.log(`crates.io warnings for ${label}: ${answer.warnings.join("; ").slice(0, 600)}`);
  } catch (error) {
    if (!(error instanceof LostAnswer)) throw error;
    outcome = await afterLostAnswer(ctx, unit, error);
    return { name, version: record.version, outcome };
  }
  await readBackVersion(ctx, unit);
  ctx.log(`${label} published; the version API serves the checked archive's checksum ${record.sha256}`);
  return { name, version: record.version, outcome };
}

/**
 * Uploads each named crate from `outDir` unless the registry already serves it. `registry`, `fetchImpl`, `wait`, `log`,
 * `readMetadata` and `readbackPause` (the pause between readback looks, in ms) are values for tests; the publishing command line never sets them.
 */
/**
 * The registry's version API as the planner and the wait read it: one request at a time, at least `gapMs` after the one before, with
 * this module's User-Agent. `now` and `wait` are values for tests.
 */
export function apiClient({ fetchImpl = fetch, wait = sleep, now = Date.now, gapMs = API_GAP_MS } = {}) {
  let last = null;
  return async (url) => {
    if (last !== null) {
      const pause = last + gapMs - now();
      if (pause > 0) await wait(pause);
    }
    last = now();
    return fetchImpl(url, { headers: { accept: "application/json", "user-agent": USER_AGENT }, redirect: "error", signal: AbortSignal.timeout(30_000) });
  };
}

/**
 * The versions of a crate that the registry's API lists: [{ num, yanked }], or [] for a name crates.io does not hold (404 is an
 * answer). Any other status, or a body that is not a crate document, throws: the caller then has no answer from the API.
 */
export async function crateVersions(name, fetchAt, base = CRATES_API_URL) {
  const response = await fetchAt(`${base}${name}`);
  if (response.status === 404) return [];
  let doc;
  try { doc = JSON.parse(await response.text()); } catch { doc = null; }
  if (!response.ok || !Array.isArray(doc?.versions)) throw new Error(`HTTP ${response.status} from the crates.io API for ${name}; not read as a crate`);
  return doc.versions.map((version) => ({ num: String(version.num), yanked: version.yanked === true }));
}

export async function ownerUpload({ outDir, crates, token, registry = OFFICIAL, fetchImpl = fetch, wait = sleep, log = defaultLog, readMetadata = packagedMetadata, readbackPause = READBACK_PAUSE_MS }) {
  const redact = (text) => String(text ?? "").split(token).join("<redacted>");
  const ctx = { token, redact, wait, log, readbackPause, fetchAt: (url, init) => fetchImpl(onRegistry(registry, url), init) };
  const rows = [];
  for (const name of crates) rows.push(await ownerUploadOne(ctx, outDir, name, readMetadata));
  return rows;
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const [outDir, ...crates] = process.argv.slice(2);
  const token = process.env.CARGO_REGISTRY_TOKEN;
  if (process.argv.slice(2).some((arg) => arg.startsWith("--") || arg.includes("://"))) {
    process.stderr.write("refused: a registry address is not taken from the command line; the publishing route uses crates.io only\n");
    process.exit(2);
  }
  if (process.env[REGISTRY_ENV] !== undefined) {
    process.stderr.write(`refused: ${REGISTRY_ENV} is set; the publishing route uses crates.io only\n`);
    process.exit(2);
  }
  if (!outDir || crates.length === 0 || !token) {
    process.stderr.write("usage: owner-upload.mjs <out-dir> <crate>... with CARGO_REGISTRY_TOKEN set\n");
    process.exit(2);
  }
  ownerUpload({ outDir, crates, token }).catch((error) => {
    process.stderr.write(`${String(error.message).split(token).join("<redacted>")}\n`);
    process.exitCode = 1;
  });
}

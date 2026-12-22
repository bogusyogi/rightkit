// The only input of `right-release package` for a Tauri recipe target: the unsigned app the gate's build step stored for the commit.
// `gate stored --commit <sha> --to build` names it; this copies it out of the store, checks every file against the reply's SHA-256
// map before anything is signed, and validates unsigned-app.json. There is no other source and no path to name one.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { readGateStored } from "./gate-release-admission.mjs";
import { MIN_GATE_FOR_STORED_APP } from "./sign-half.mjs";
import { UNSIGNED_APP_KEY, STORE_OUTPUT, UNSIGNED_APP_FILE, UnsignedAppError, isLinkValue, compareDigests, describeDiff, digestsAgree, treeDigests, validateUnsignedApp } from "./unsigned-app.mjs";

export class StoredAppError extends Error {
  constructor(message) { super(message); this.name = "StoredAppError"; this.code = "RK_STORED_APP"; }
}
const fail = (message) => { throw new StoredAppError(message); };
export const STORED_APP_NEXT = `run \`gate build\` for this commit with gate ${MIN_GATE_FOR_STORED_APP} or later (it derives the build-app step that stores the unsigned app; an older gate stores none, and \`gate version\` says which is installed), then run \`right-release package\` again`;

/** The one stored step whose files include app/unsigned-app.json. A step the gate marked kind "app" is accepted; the file is what identifies it. */
export function selectStoredApp(stored, { commit, platform, allowMissing = false } = {}) {
  if (!stored || stored.early) fail(`the gate could not say what it stored for ${commit ?? "the commit"}: ${(stored?.problems ?? ["no answer"]).join("; ")}`);
  if (stored.ok !== true) fail(`the gate does not report ${commit ?? "the commit"} as built and tested (class A pass, tests pass, every output kept): ${(stored.problems ?? []).slice(0, 6).join("; ")}; ${STORED_APP_NEXT}`);
  const steps = Array.isArray(stored.steps) ? stored.steps : [];
  const found = steps.filter((step) => Object.hasOwn(step.files ?? {}, UNSIGNED_APP_KEY));
  if (found.length === 0 && allowMissing) return null;
  if (found.length === 0) fail(`no stored build step of ${commit ?? "the commit"} keeps ${UNSIGNED_APP_KEY}: the gate has no unsigned app for it; ${STORED_APP_NEXT}`);
  if (found.length > 1) fail(`${found.length} stored build steps keep ${UNSIGNED_APP_KEY} (${found.map((step) => `${step.workspace}/${step.step}`).join(", ")}); exactly one unsigned app may be stored for a commit`);
  const [step] = found;
  if (step.kind !== null && step.kind !== undefined && step.kind !== STORE_OUTPUT) fail(`the stored step ${step.workspace}/${step.step} is kind ${JSON.stringify(step.kind)}, not "app"`);
  const outside = Object.keys(step.files).filter((rel) => !rel.startsWith(`${STORE_OUTPUT}/`));
  if (outside.length) fail(`the stored step ${step.workspace}/${step.step} keeps files outside ${STORE_OUTPUT}/ (${outside.slice(0, 3).join(", ")}); an unsigned app step stores ${STORE_OUTPUT}/ only`);
  for (const [rel, value] of Object.entries(step.files)) {
    if (!isLinkValue(value)) continue;
    const target = value.slice("link to ".length).replaceAll("\\", "/");
    const landed = path.posix.normalize(path.posix.join(path.posix.dirname(rel), target));
    if (!target || path.posix.isAbsolute(target) || /^[A-Za-z]:/.test(target) || !(landed === STORE_OUTPUT || landed.startsWith(`${STORE_OUTPUT}/`))) fail(`the stored step ${step.workspace}/${step.step} keeps a link that leaves the app (${rel} -> ${target}); nothing was signed`);
  }
  const selected = { workspace: step.workspace, step: step.step, kind: step.kind ?? null, folder: step.folder, files: step.files };
  if (platform !== undefined) {
    const metadata = readStoredMetadata(selected);
    if (platform !== "mac" && platform !== "win") fail("stored app platform must be mac or win");
    if (metadata?.platform !== platform) fail(`unsigned-app.json platform is ${JSON.stringify(metadata?.platform ?? null)}, not ${JSON.stringify(platform)}`);
    selected.metadata = metadata;
  }
  return selected;
}

// Selection needs the producer's identity. A consumer must also validate the payload contract before trusting it.
function readStoredMetadata(selected, { root = selected.folder, fsImpl = fs } = {}) {
  try {
    const dir = path.join(root, STORE_OUTPUT);
    const file = path.join(dir, UNSIGNED_APP_FILE);
    if (!fsImpl.lstatSync(dir).isDirectory() || !fsImpl.lstatSync(file).isFile()) fail(`expected a regular file at ${UNSIGNED_APP_KEY} in the stored app`);
    const bytes = fsImpl.readFileSync(file);
    if (createHash("sha256").update(bytes).digest("hex") !== selected.files[UNSIGNED_APP_KEY]) fail(`${UNSIGNED_APP_KEY} differs from the gate's SHA-256`);
    return JSON.parse(bytes.toString("utf8"));
  } catch (error) {
    if (error instanceof StoredAppError) throw error;
    fail(`cannot read ${UNSIGNED_APP_KEY} (${error.message})`);
  }
}

/** Package and its worker always verify a fresh read of the copied tree. */
export function readStoredAppDocument(selected, expect, options) {
  const metadata = readStoredMetadata(selected, options);
  try { return validateUnsignedApp(metadata, expect); } catch (error) {
    if (error instanceof UnsignedAppError) fail(error.message);
    throw error;
  }
}

/**
 * Every link among `files` must, followed for real in the verified copy, end inside the copy. The text check in selectStoredApp cannot
 * see a link that goes through another link (up -> . then esc -> up/..); the file system can. `resolve` is the real-path lookup and
 * throws for a path that does not exist. A link whose end does not exist is judged by the last folder that does.
 */
export function assertLinksStayInside(files, { workDir, copy, resolve }) {
  const top = resolve(copy);
  for (const [rel, value] of Object.entries(files)) {
    if (!isLinkValue(value)) continue;
    let landed = resolve(path.dirname(path.join(workDir, rel)));
    for (const part of value.slice("link to ".length).replaceAll("\\", "/").split("/")) {
      if (part === "" || part === ".") continue;
      if (part === "..") { landed = path.dirname(landed); continue; }
      try { landed = resolve(path.join(landed, part)); } catch { break; }
    }
    const inside = path.relative(top, landed);
    if (inside === ".." || inside.startsWith(`..${path.sep}`) || path.isAbsolute(inside)) fail(`the stored link ${rel} leads outside the app (${landed}); nothing was signed`);
  }
}

/** Copy the stored `app/` into `workDir` and require the copy to hold exactly the reply's files: no missing, extra or changed one. */
export function copyAndVerifyStored(selected, { workDir, fsImpl = fs } = {}) {
  const source = path.join(selected.folder, STORE_OUTPUT);
  if (!fsImpl.existsSync(source)) fail(`the gate's stored folder ${source} does not exist`);
  fsImpl.rmSync(workDir, { recursive: true, force: true });
  fsImpl.mkdirSync(workDir, { recursive: true });
  const copy = path.join(workDir, STORE_OUTPUT);
  fsImpl.cpSync(source, copy, { recursive: true, verbatimSymlinks: true, preserveTimestamps: true });
  const diff = compareDigests(selected.files, treeDigests(copy, { prefix: `${STORE_OUTPUT}/`, fsImpl }));
  if (!digestsAgree(diff)) fail(`the stored app is not what the gate's reply lists (${describeDiff(diff)}); nothing was signed`);
  assertLinksStayInside(selected.files, { workDir, copy, resolve: (file) => fsImpl.realpathSync(file) });
  return copy;
}

/**
 * Ask the gate, select the one stored unsigned app, copy it to `workDir` and verify it. Returns the verified document and digests.
 * `expect` is { platform, app, version }: unsigned-app.json must say the same. Its commit is the one the app was built at, and the gate
 * reuses an app whose inputs did not change: what ties the app to `commit` is the gate's own reply for `commit`, which lists every file
 * of it, unsigned-app.json too (Adrian, 22 December 2026). The seal names both commits (producer.builtCommit).
 */
export function acquireStoredApp({ commit, repo, workDir, expect, readStored = readGateStored, fsImpl = fs } = {}) {
  const stored = readStored({ commit, to: "build", repo });
  const selected = selectStoredApp(stored, { commit });
  copyAndVerifyStored(selected, { workDir, fsImpl });
  const document = readStoredAppDocument(selected, expect, { root: workDir, fsImpl });
  const expected = Object.fromEntries(Object.entries(selected.files).map(([rel, value]) => [rel.slice(STORE_OUTPUT.length + 1), value]));
  return { stored, selected, document, expected, workDir };
}

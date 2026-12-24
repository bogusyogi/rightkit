// The unsigned app the build half (`right-release build-app`) leaves in the gate's store and the sign half (`right-release package`)
// signs: one directory, `app/`, holding the unsigned payload and `unsigned-app.json` (schema rightkit.unsigned-app/1).
// This file owns the document, the tree digests both halves compare, and the copy out of the store. Nothing here signs or compiles.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { removeDanglingLinks } from "./release-cache-mode.mjs";

export const UNSIGNED_APP_SCHEMA = "rightkit.unsigned-app/1";
export const UNSIGNED_APP_FILE = "unsigned-app.json";
export const STORE_OUTPUT = "app";
export const UNSIGNED_APP_KEY = `${STORE_OUTPUT}/${UNSIGNED_APP_FILE}`;
const ROLES = new Set(["app", "exe", "staging", "sidecar", "externalBin", "receipt", "identity", "file"]);
const PLATFORMS = new Set(["mac", "win"]);
const FULL_COMMIT = /^[0-9a-f]{40}$/;
const LINK_PREFIX = "link to ";

export class UnsignedAppError extends Error {
  constructor(message) { super(message); this.name = "UnsignedAppError"; this.code = "RK_UNSIGNED_APP"; }
}
const fail = (message) => { throw new UnsignedAppError(message); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const posix = (value) => String(value).replaceAll("\\", "/");
export const insideRelative = (value) => typeof value === "string" && value !== "" && !path.posix.isAbsolute(posix(value)) && !/^[A-Za-z]:/.test(value) && !posix(value).split("/").some((part) => part === ".." || part === "" || part === ".");
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** The SHA-256 that stands for a link in a seal: the digest of the gate's own text for it, "link to <target>". */
export const linkDigest = (value) => sha256(Buffer.from(String(value), "utf8"));
export const isLinkValue = (value) => typeof value === "string" && value.startsWith(LINK_PREFIX);

export function unsignedAppDocument({ app, version, platform, triples, commit, payload, tools = {}, featureTree = null, lockfiles, resources = null }) {
  const doc = { schema: UNSIGNED_APP_SCHEMA, app, version, platform, triples: [...triples], commit, payload: payload.map((entry) => ({ role: entry.role, store: posix(entry.store), restoreTo: posix(entry.restoreTo) })), tools, ...(featureTree ? { featureTree } : {}) };
  if (lockfiles !== undefined) doc.lockfiles = { ...lockfiles };
  if (resources) doc.resources = { ...resources };
  validateUnsignedApp(doc);
  return doc;
}

/** Throws UnsignedAppError unless `doc` is a well-formed unsigned-app.json that matches every identity in `expect` that is given. */
export function validateUnsignedApp(doc, expect = {}) {
  if (!isObject(doc)) fail("unsigned-app.json is not a JSON object");
  if (doc.schema !== UNSIGNED_APP_SCHEMA) fail(`unsigned-app.json has schema ${JSON.stringify(doc.schema ?? null)}, not ${UNSIGNED_APP_SCHEMA}`);
  for (const key of ["app", "version"]) if (typeof doc[key] !== "string" || !doc[key]) fail(`unsigned-app.json has no ${key}`);
  if (!PLATFORMS.has(doc.platform)) fail(`unsigned-app.json platform ${JSON.stringify(doc.platform ?? null)} is not mac or win`);
  if (!FULL_COMMIT.test(doc.commit ?? "")) fail("unsigned-app.json commit is not a full 40-hex commit id");
  if (doc.lockfiles !== undefined && (!isObject(doc.lockfiles) || Object.entries(doc.lockfiles).some(([name, digest]) =>
    !insideRelative(name) || !["Cargo.lock", "pnpm-lock.yaml"].includes(path.posix.basename(name)) || typeof digest !== "string" || !/^[0-9a-f]{64}$/.test(digest)))) {
    fail("unsigned-app.json lockfiles must map relative lockfile paths to SHA-256 digests");
  }
  if (doc.resources !== undefined && (!isObject(doc.resources) || Object.values(doc.resources).some((digest) => typeof digest !== "string" || !/^[0-9a-f]{64}$/.test(digest)))) {
    fail("unsigned-app.json resources must map resource paths to SHA-256 digests");
  }
  if (!Array.isArray(doc.triples) || !doc.triples.length || doc.triples.some((t) => typeof t !== "string" || !t)) fail("unsigned-app.json triples must list at least one target triple");
  if (!Array.isArray(doc.payload) || !doc.payload.length) fail("unsigned-app.json lists no payload");
  const seen = new Set();
  for (const entry of doc.payload) {
    if (!isObject(entry) || !ROLES.has(entry.role) || !insideRelative(entry.store) || !insideRelative(entry.restoreTo)) fail(`unsigned-app.json payload entry ${JSON.stringify(entry)} is not { role, store, restoreTo } with relative paths inside the app`);
    if (entry.store === UNSIGNED_APP_FILE) fail("unsigned-app.json payload names unsigned-app.json itself");
    if (seen.has(entry.restoreTo)) fail(`unsigned-app.json payload restores ${entry.restoreTo} twice`);
    seen.add(entry.restoreTo);
  }
  if (!doc.payload.some((entry) => entry.role === "app" || entry.role === "exe" || entry.role === "staging")) fail("unsigned-app.json payload has no app, exe or staging root");
  for (const [key, label] of [["commit", "commit"], ["platform", "platform"], ["app", "app"], ["version", "version"]]) {
    if (expect[key] !== undefined && doc[key] !== expect[key]) fail(`unsigned-app.json ${label} is ${JSON.stringify(doc[key])}, not ${JSON.stringify(expect[key])}`);
  }
  return doc;
}

/** Every file and link under `root` as { "<relative path>": sha256 hex | "link to <target>" }; any other kind of entry throws. */
export function treeDigests(root, { prefix = "", fsImpl = fs } = {}) {
  const found = {};
  const walk = (dir, relative) => {
    for (const entry of fsImpl.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      const key = relative ? `${relative}/${entry.name}` : entry.name;
      if (entry.isSymbolicLink()) found[`${prefix}${key}`] = `${LINK_PREFIX}${fsImpl.readlinkSync(full)}`;
      else if (entry.isDirectory()) walk(full, key);
      else if (entry.isFile()) found[`${prefix}${key}`] = sha256(fsImpl.readFileSync(full));
      else fail(`${full} is neither a file, a link nor a folder`);
    }
  };
  const stat = fsImpl.lstatSync(root);
  if (stat.isDirectory()) walk(root, "");
  else if (stat.isSymbolicLink()) found[prefix.replace(/\/$/, "")] = `${LINK_PREFIX}${fsImpl.readlinkSync(root)}`;
  else found[prefix.replace(/\/$/, "")] = sha256(fsImpl.readFileSync(root));
  return found;
}

/** What differs between two digest maps: { missing, extra, changed } (empty arrays when they agree). */
export function compareDigests(expected, actual) {
  const keys = (map) => Object.keys(map);
  return {
    missing: keys(expected).filter((key) => !Object.hasOwn(actual, key)).sort(),
    extra: keys(actual).filter((key) => !Object.hasOwn(expected, key)).sort(),
    changed: keys(expected).filter((key) => Object.hasOwn(actual, key) && expected[key] !== actual[key]).sort(),
  };
}
export const digestsAgree = (diff) => !diff.missing.length && !diff.extra.length && !diff.changed.length;
export const describeDiff = (diff) => `missing: ${diff.missing.slice(0, 5).join(", ") || "none"}; extra: ${diff.extra.slice(0, 5).join(", ") || "none"}; changed: ${diff.changed.slice(0, 5).join(", ") || "none"}`;

const copyTree = (from, to, fsImpl) => {
  fsImpl.rmSync(to, { recursive: true, force: true });
  fsImpl.mkdirSync(path.dirname(to), { recursive: true });
  fsImpl.cpSync(from, to, { recursive: true, verbatimSymlinks: true, preserveTimestamps: true, force: true });
};

/** Build half: copy each payload source (absolute) into `outDir` (the step's `app/`) and write unsigned-app.json beside it. */
export function writeUnsignedApp({ outDir, document, sources, fsImpl = fs }) {
  fsImpl.rmSync(outDir, { recursive: true, force: true });
  fsImpl.mkdirSync(outDir, { recursive: true });
  for (const entry of document.payload) {
    const from = sources.get(entry.store);
    if (!from || !fsImpl.existsSync(from)) fail(`the payload ${entry.store} (${entry.role}) was not produced: ${from ?? "no source"}`);
    copyTree(from, path.join(outDir, ...entry.store.split("/")), fsImpl);
  }
  fsImpl.writeFileSync(path.join(outDir, UNSIGNED_APP_FILE), `${JSON.stringify(document, null, 2)}\n`);
  return path.join(outDir, UNSIGNED_APP_FILE);
}

/**
 * Sign half: put each verified payload root of `workDir/app` at the path `resolve(restoreTo)` names, then compare what landed with the
 * digests the gate reported for it. `expected` is the reply's map without the `app/` prefix.
 */
export function restoreUnsignedApp({ workDir, document, expected, resolve, fsImpl = fs }) {
  const restored = [];
  for (const entry of document.payload) {
    const from = path.join(workDir, STORE_OUTPUT, ...entry.store.split("/"));
    const to = resolve(entry.restoreTo);
    const inside = path.normalize(entry.restoreTo);
    removeDanglingLinks(to, { fs: fsImpl, below: to.endsWith(inside) ? to.slice(0, -inside.length) : path.dirname(to) });
    copyTree(from, to, fsImpl);
    const want = Object.fromEntries(Object.entries(expected).filter(([key]) => key === entry.store || key.startsWith(`${entry.store}/`)).map(([key, value]) => [key === entry.store ? "" : key.slice(entry.store.length + 1), value]));
    const got = treeDigests(to, { fsImpl });
    const gotKeyed = fsImpl.lstatSync(to).isDirectory() ? got : { "": Object.values(got)[0] };
    const diff = compareDigests(want, gotKeyed);
    if (!digestsAgree(diff)) fail(`${entry.restoreTo} does not hold what the gate stored after the copy (${describeDiff(diff)}); nothing was signed`);
    restored.push({ role: entry.role, path: to, restoreTo: entry.restoreTo });
  }
  return restored;
}

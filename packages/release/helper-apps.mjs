// `targets.mac.macPackage.helperApps`: another team's finished .app put inside the built one, before any signing. The release then signs it with
// the rest of the bundle, inside out; `sign.nestedCode` carries the entitlements file of each helper.
import * as nodeFs from "node:fs";
import path from "node:path";
import { gunzipSync } from "node:zlib";
import { spawnSync as nodeSpawnSync } from "./background-process.mjs";
import { mainExecutableName } from "./mac-bundle-signing.mjs";
import { machoFiles } from "./mac-code-check.mjs";

export class HelperAppsError extends Error {
  constructor(message, options) { super(message, options); this.name = "HelperAppsError"; this.code = "HELPER_APPS_INVALID"; }
}
const fail = (message) => { throw new HelperAppsError(message); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const KEYS = ["from", "to", "licence", "entitlements", "archs"];
const ARCHS = ["arm64", "x86_64"];
export const HELPER_LICENCES_DIR = "Contents/Resources/LICENSES";
const SYSTEM_TAR = process.platform === "win32" ? path.win32.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";

const inside = (value) => typeof value === "string" && value !== "" && !value.includes("\\") && !value.includes("\0")
  && !path.posix.isAbsolute(value) && !/^[A-Za-z]:/.test(value) && value.replace(/\/$/, "").split("/").every((part) => part !== "" && part !== "." && part !== "..");

export function validateHelperApps(value, { label = "helperApps" } = {}) {
  if (!Array.isArray(value) || !value.length) fail(`${label} must be a non-empty array of { from, to, licence, entitlements?, archs? }`);
  const helpers = value.map((helper, index) => {
    const at = `${label}[${index}]`;
    if (!isObject(helper)) fail(`${at} must be an object`);
    const unknown = Object.keys(helper).filter((key) => !KEYS.includes(key));
    if (unknown.length) fail(`${at} has unknown key(s): ${unknown.join(", ")} (allowed: ${KEYS.join(", ")})`);
    const { from, to, licence, entitlements, archs } = helper;
    if (!inside(from) || !/(\.app\/?|\.tar\.gz|\.tgz)$/i.test(from)) fail(`${at}.from must be an app-relative .tar.gz, .tgz or .app`);
    if (typeof to !== "string" || !/^Contents\/Helpers\/[A-Za-z0-9_][A-Za-z0-9_. -]*\.app$/.test(to)) fail(`${at}.to must be Contents/Helpers/<Name>.app`);
    if (!inside(licence)) fail(`${at}.licence is required: the path of the licence text inside the helper app`);
    if (entitlements !== undefined && (typeof entitlements !== "string" || !entitlements.trim())) fail(`${at}.entitlements must be a path string`);
    if (archs !== undefined && (!Array.isArray(archs) || !archs.length || archs.some((arch) => !ARCHS.includes(arch)) || new Set(archs).size !== archs.length)) fail(`${at}.archs must list ${ARCHS.join(" and/or ")}`);
    return { from, to, licence, ...(entitlements ? { entitlements } : {}), ...(archs ? { archs } : {}) };
  });
  const places = helpers.map((helper) => helper.to.toLowerCase());
  if (new Set(places).size !== places.length) fail(`${label} destinations must not repeat`);
  return helpers;
}

export const helperAppNestedCode = (helpers) => Object.fromEntries(helpers.map((helper) => [helper.to, helper.entitlements ? { entitlements: helper.entitlements } : {}]));

/** The members of a tar stream, read from its headers: what the archive says, not what an extractor makes of it. */
export function tarMembers(bytes) {
  const members = [];
  const text = (buffer) => { const end = buffer.indexOf(0); return buffer.subarray(0, end < 0 ? buffer.length : end).toString("utf8"); };
  const number = (field) => {
    if (field[0] & 0x80) return [...field].reduce((total, byte, index) => total * 256 + (index ? byte : byte & 0x7f), 0);
    const octal = text(field).trim();
    if (!/^[0-7]*$/.test(octal)) fail("the archive has a member of no readable size");
    return octal ? parseInt(octal, 8) : 0;
  };
  let next = {};
  let at = 0;
  for (;;) {
    if (at + 512 > bytes.length) fail("the archive ends inside a header");
    const header = bytes.subarray(at, at + 512);
    if (header.every((byte) => byte === 0)) {
      // Some extractors read on past an end mark, so nothing may follow it.
      if (!bytes.subarray(at).every((byte) => byte === 0)) fail("the archive holds data after its end mark");
      return members;
    }
    const type = String.fromCharCode(header[156] || 48);
    const size = "size" in next && type !== "x" && type !== "g" && type !== "L" && type !== "K" ? Number(next.size) : number(header.subarray(124, 136));
    const body = bytes.subarray(at + 512, at + 512 + size);
    if (!Number.isSafeInteger(size) || size < 0 || body.length !== size) fail("the archive ends inside a member");
    at += 512 + Math.ceil(size / 512) * 512;
    if (type === "x" || type === "g") {
      for (let from = 0; from < body.length;) {
        const space = body.indexOf(32, from);
        const length = Number(body.subarray(from, space).toString("utf8"));
        if (space < 0 || !Number.isSafeInteger(length) || length <= space - from) fail("the archive has a malformed extended header");
        const [key, ...value] = body.subarray(space + 1, from + length - 1).toString("utf8").split("=");
        if (type === "x") next[key] = value.join("=");
        else if (key === "path" || key === "linkpath" || key === "size") fail("the archive renames members from a global header");
        from += length;
      }
      continue;
    }
    if (type === "L") { next.path = text(body); continue; }
    if (type === "K") { next.linkpath = text(body); continue; }
    const prefix = header.subarray(257, 263).toString("latin1") === "ustar\0" ? text(header.subarray(345, 500)) : "";
    const name = next.path ?? (prefix ? `${prefix}/${text(header.subarray(0, 100))}` : text(header.subarray(0, 100)));
    members.push({ name, type, link: next.linkpath ?? text(header.subarray(157, 257)) });
    next = {};
  }
}

/** Refuses hard links, anything but files, folders and symbolic links, names that leave the folder, and a path through a link. */
export function assertSafeMembers(members, label = "the archive") {
  const key = (name) => name.replace(/^(\.\/)+/, "").replace(/\/+$/, "").normalize("NFC").toLowerCase();
  const links = new Set();
  for (const { name, type } of members) {
    if (name.startsWith("/") || name.includes("\\") || name.split("/").includes("..")) fail(`${label} has an unsafe member: ${name}`);
    if (type === "1") fail(`${label} holds a hard link: ${name}`);
    if (!["0", "7", "5", "2"].includes(type)) fail(`${label} holds a member that is no file, folder or symbolic link: ${name}`);
    if (type === "2") links.add(key(name));
  }
  const seen = new Set();
  for (const { name } of members) {
    const parts = key(name).split("/");
    for (let end = 1; end < parts.length; end += 1) if (links.has(parts.slice(0, end).join("/"))) fail(`${label} puts a file through a link: ${name}`);
    const whole = parts.join("/");
    if (links.has(whole) && seen.has(whole)) fail(`${label} names a link twice: ${name}`);
    seen.add(whole);
  }
}

function assertLinksStayInside(root) {
  const real = nodeFs.realpathSync(root);
  const walk = (dir) => {
    for (const entry of nodeFs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isSymbolicLink()) {
        const relative = path.relative(real, nodeFs.realpathSync(full));
        if (path.isAbsolute(nodeFs.readlinkSync(full)) || path.isAbsolute(relative) || relative === ".." || relative.startsWith(`..${path.sep}`)) fail(`link leaves the helper app: ${full}`);
      } else if (entry.isDirectory()) walk(full);
    }
  };
  walk(root);
}

/** Put the .app at `source` (a .app folder, or a .tar.gz holding one .app at its top) at `destination`, replacing what is there. */
export function placeHelperApp({ source, destination, scratch, run = nodeSpawnSync, tar = SYSTEM_TAR }) {
  const staging = nodeFs.mkdtempSync(path.join(scratch, ".helper-app-"));
  try {
    let unpacked;
    if (nodeFs.statSync(source).isDirectory()) {
      unpacked = path.join(staging, path.basename(destination));
      nodeFs.cpSync(source, unpacked, { recursive: true, verbatimSymlinks: true });
    } else {
      assertSafeMembers(tarMembers(gunzipSync(nodeFs.readFileSync(source))), source);
      // The archive is named relative to the folder tar runs in: GNU tar reads "C:" as another computer.
      const result = run(tar, ["-xzf", path.relative(staging, source)], { cwd: staging, encoding: "utf8", maxBuffer: 1 << 24 });
      if (!result || result.error || result.status !== 0) fail(`tar could not unpack ${source}: ${result?.error?.message ?? (String(result?.stderr ?? "").trim() || result?.status)}`);
      const top = nodeFs.readdirSync(staging).filter((name) => !name.startsWith("._"));
      if (top.length !== 1 || !/\.app$/i.test(top[0]) || !nodeFs.lstatSync(path.join(staging, top[0])).isDirectory()) fail(`${source} must hold exactly one .app at its top, not: ${top.join(", ") || "nothing"}`);
      unpacked = path.join(staging, top[0]);
    }
    if (!nodeFs.existsSync(path.join(unpacked, "Contents", "Info.plist"))) fail(`${source} holds no Contents/Info.plist`);
    assertLinksStayInside(unpacked);
    nodeFs.rmSync(destination, { recursive: true, force: true });
    nodeFs.mkdirSync(path.dirname(destination), { recursive: true });
    nodeFs.renameSync(unpacked, destination);
  } finally {
    nodeFs.rmSync(staging, { recursive: true, force: true });
  }
}

function copyLicence({ app, placed, helper }) {
  const source = path.join(placed, ...helper.licence.replace(/\/$/, "").split("/"));
  let real;
  try { real = nodeFs.realpathSync(source); } catch { fail(`${helper.to}: the licence text ${helper.licence} is not inside the helper app`); }
  const relative = path.relative(nodeFs.realpathSync(placed), real);
  if (relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) fail(`${helper.to}: the licence text ${helper.licence} leaves the helper app`);
  const folder = path.join(app, ...HELPER_LICENCES_DIR.split("/"), path.basename(helper.to, ".app"));
  nodeFs.mkdirSync(folder, { recursive: true });
  nodeFs.cpSync(real, path.join(folder, path.basename(source)), { recursive: true, dereference: true });
}

/** Dev signing reads the same per-helper entitlements as a release. */
export function helperAppEntitlementMapFromConfig(config) {
  const raw = config?.targets?.mac?.macPackage?.helperApps;
  if (raw === undefined) return undefined;
  return Object.fromEntries(validateHelperApps(raw, { label: "targets.mac.macPackage.helperApps" }).filter((helper) => helper.entitlements).map((helper) => [helper.to, helper.entitlements]));
}

const plistKeys = (text) => [...String(text).matchAll(/<key>([^<]+)<\/key>/g)].map((match) => match[1]);

/** The entitlements its makers signed into the helper's programs that our signature will not carry, one row per file. */
function droppedEntitlements({ app, placed, configured, run, mainName }) {
  const main = path.join(placed, "Contents", "MacOS", mainName(placed));
  return machoFiles(placed).flatMap((file) => {
    const read = run("codesign", ["--display", "--xml", "--entitlements", "-", file], { encoding: "utf8" });
    if (!read || read.error || read.status !== 0) return [];
    const keeps = path.resolve(file) === path.resolve(main) ? configured : [];
    const keys = plistKeys(read.stdout).filter((key) => !keeps.includes(key));
    return keys.length ? [{ file: path.relative(app, file).split(path.sep).join("/"), keys }] : [];
  });
}

/** Place every helper in `app`, copy its licence text beside the app's own, and say which entitlements will be lost. */
export function placeHelperApps({ appRoot, app, helpers, log = () => {}, run = nodeSpawnSync, mainName = mainExecutableName, place = placeHelperApp }) {
  const dropped = [];
  for (const helper of helpers) {
    const source = path.resolve(appRoot, helper.from);
    if (!nodeFs.existsSync(source)) fail(`helperApps source not found: ${helper.from}`);
    const configured = helper.entitlements ? plistKeys(nodeFs.readFileSync(path.resolve(appRoot, helper.entitlements), "utf8")) : [];
    const placed = path.join(app, ...helper.to.split("/"));
    place({ source, destination: placed, scratch: path.dirname(app), run });
    copyLicence({ app, placed, helper });
    for (const row of droppedEntitlements({ app, placed, configured, run, mainName })) {
      log(`helperApps: ${row.file}: entitlements dropped by our signature: ${row.keys.join(", ")}`);
      dropped.push(row);
    }
  }
  return { placed: helpers.map((helper) => helper.to), dropped };
}

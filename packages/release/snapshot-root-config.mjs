import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export const HOST_CONFIG_SCHEMA = "rightkit.gate-host-config/1";
export const HOST_CONFIG_DIR = path.posix.join(".config", "rightkit");
export const HOST_CONFIG_NAME = "gate.json";

export class HostConfigError extends Error {
  constructor(message) { super(message); this.code = "host-config"; }
}

export function accountHome() {
  try { const h = os.userInfo().homedir; if (h) return h; } catch {  }
  return os.homedir();
}

export function hostConfigFile(home = accountHome()) {
  return path.posix.join(home, HOST_CONFIG_DIR, HOST_CONFIG_NAME);
}

const groupOrOtherWrites = (mode) => (Number(mode) & 0o022) !== 0;

export function readSnapshotRootConfig(file, { getuid = process.getuid?.bind(process) } = {}) {
  let st;
  try { st = fs.lstatSync(file); } catch (e) { if (e.code === "ENOENT" || e.code === "ENOTDIR") return null; throw new HostConfigError(`gate host configuration ${file} cannot be inspected: ${e.code ?? e.message}`); }
  const refuse = (why) => new HostConfigError(`gate host configuration ${file} ${why}`);
  if (!st.isFile()) throw refuse("is not a regular file (a link is never followed: a setting reached through one could live inside a repository)");
  if (getuid) {
    const uid = getuid();
    let dirSt;
    try { dirSt = fs.lstatSync(path.dirname(file)); } catch (e) { throw refuse(`has a directory that cannot be inspected: ${e.code ?? e.message}`); }
    if (st.uid !== uid) throw refuse(`is owned by uid ${st.uid}, not by this user (uid ${uid})`);
    if (groupOrOtherWrites(st.mode)) throw refuse(`is writable by group or other (mode ${(Number(st.mode) & 0o777).toString(8)}); only this user may change where snapshots live`);
    if (!dirSt.isDirectory() || dirSt.uid !== uid || groupOrOtherWrites(dirSt.mode)) throw refuse("is in a directory that is not a real directory owned by this user and closed to group and other writes");
  }
  let doc;
  try { doc = JSON.parse(fs.readFileSync(file, "utf8")); } catch (e) { throw refuse(`cannot be read as JSON: ${e.message}`); }
  if (!doc || typeof doc !== "object" || Array.isArray(doc)) throw refuse("is not a JSON object");
  if (doc.schema !== HOST_CONFIG_SCHEMA) throw refuse(`has schema ${JSON.stringify(doc.schema)}, not ${JSON.stringify(HOST_CONFIG_SCHEMA)}`);
  const unknown = Object.keys(doc).filter((k) => k !== "schema" && k !== "snapshotRoot");
  if (unknown.length) throw refuse(`has unknown key(s) ${unknown.map((k) => JSON.stringify(k)).join(", ")} (only "schema" and "snapshotRoot" exist; a misspelled key would silently select the default root)`);
  if (doc.snapshotRoot === undefined) return null;
  const root = doc.snapshotRoot;
  if (typeof root !== "string" || !root || root.includes("\0")) throw refuse('has a "snapshotRoot" that is not a non-empty string');
  if (!path.posix.isAbsolute(root)) throw refuse(`names the relative "snapshotRoot" ${JSON.stringify(root)}; it must be absolute`);
  if (root === "/" || root.endsWith("/") || path.posix.normalize(root) !== root) throw refuse(`names the "snapshotRoot" ${JSON.stringify(root)}, which is not a normalised path below the filesystem root (no "..", ".", doubled or trailing separators)`);
  return root;
}

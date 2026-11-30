import fs from "node:fs";

export class SnapshotError extends Error {
  constructor(code, message, reason) { super(message); this.code = code; if (reason) this.reason = reason; }
}

const lstat = (p) => { try { return fs.lstatSync(p, { bigint: true }); } catch (e) { if (e.code === "ENOENT" || e.code === "ENOTDIR") return null; throw e; } };
const deviceOf = (p) => fs.statSync(p, { bigint: true }).dev;

export function requireManagedRoot(managedRoot, { platform = process.platform, device = deviceOf } = {}) {
  const st = lstat(managedRoot);
  if (!st) throw new SnapshotError("refused", `the managed root ${managedRoot} does not exist: the gate never creates it (the volume may be unmounted); nothing was written`, "managed-root-missing");
  if (!st.isDirectory()) throw new SnapshotError("refused", `the managed root ${managedRoot} is not a plain directory (a link is never followed)`, "managed-root-missing");
  if (platform === "darwin") {
    let here; let boot;
    try { here = device(managedRoot); boot = device("/"); }
    catch (e) { throw new SnapshotError("error", `cannot read the device of the managed root ${managedRoot} or of /: ${e.message}`); }
    if (here === boot) throw new SnapshotError("refused", `the managed root ${managedRoot} is on the same device as / (the boot volume): a snapshot there would not be on the managed volume (is the volume mounted?)`, "managed-root-on-boot-volume");
  }
  return managedRoot;
}

import * as nodeFs from "node:fs";
import path from "node:path";

export const LOCK_GRACE_MS = 5_000;

export class IosLockError extends Error {
  constructor(code, message) { super(message); this.name = "IosLockError"; this.code = code; }
}

const processAlive = (pid) => {
  if (!Number.isInteger(Number(pid)) || Number(pid) <= 0) return false;
  try { process.kill(Number(pid), 0); return true; } catch (error) { return error.code === "EPERM"; }
};

export function acquireFileLock(file, label, { fs = nodeFs, isAlive = processAlive, pid = process.pid, now = () => Date.now(), graceMs = LOCK_GRACE_MS } = {}) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const locked = (detail) => new IosLockError("IOS_UPLOAD_LOCKED", `${label} is already running (${detail}, lock ${file})`);
  for (let attempt = 0; attempt < 5; attempt += 1) {
    try {
      const fd = fs.openSync(file, "wx");
      try { fs.writeFileSync(fd, `${JSON.stringify({ pid, label, startedAt: new Date().toISOString() })}\n`); } finally { fs.closeSync(fd); }
      let released = false;
      const release = () => {
        if (released) return;
        released = true;
        process.removeListener("exit", release);
        try { fs.unlinkSync(file); } catch {  }
      };
      process.on("exit", release);
      return { release };
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
    }
    let raw;
    try { raw = fs.readFileSync(file, "utf8"); } catch (error) {
      if (error.code === "ENOENT") continue;
      throw error;
    }
    let holder;
    try { holder = JSON.parse(raw); } catch { holder = undefined; }
    if (holder && typeof holder === "object") {
      if (isAlive(holder.pid) && holder.pid !== pid) throw locked(`pid ${holder.pid}`);
    } else {
      let age;
      try { age = now() - fs.statSync(file).mtimeMs; } catch (error) { if (error.code === "ENOENT") continue; throw error; }
      if (age < graceMs) throw locked("its lock file is still being written");
    }
    const tombstone = `${file}.stale-${pid}-${now()}-${Math.random().toString(16).slice(2)}`;
    try { fs.renameSync(file, tombstone); } catch (error) {
      if (error.code === "ENOENT") continue;
      throw error;
    }
    let taken;
    try { taken = fs.readFileSync(tombstone, "utf8"); } catch { taken = raw; }
    if (taken !== raw) {
      try { fs.linkSync(tombstone, file); } catch {  }
      try { fs.unlinkSync(tombstone); } catch {  }
      throw locked("another process took the lock while it was being replaced");
    }
    try { fs.unlinkSync(tombstone); } catch {  }
  }
  throw new IosLockError("IOS_UPLOAD_LOCKED", `${label}: cannot take the lock ${file}`);
}

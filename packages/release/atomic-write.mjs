import { randomBytes } from "node:crypto";
import nodeFs from "node:fs";
import path from "node:path";

export const ATOMIC_WRITE_FAILED = "RK_ATOMIC_WRITE";

export class AtomicWriteError extends Error {
  constructor(step, file, cause) {
    super(`atomic write of ${file} failed at ${step}: ${cause?.message ?? cause}`);
    this.name = "AtomicWriteError";
    this.code = ATOMIC_WRITE_FAILED;
    this.step = step;
    this.file = file;
    if (cause) this.cause = cause;
  }
}

export function writeFileAtomic(file, data, { mode, fs = nodeFs } = {}) {
  const dir = path.dirname(file);
  const temp = path.join(dir, `.${path.basename(file)}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`);
  let step = "mkdir";
  let fd;
  let created = false;
  try {
    fs.mkdirSync(dir, { recursive: true });
    let keep = mode;
    if (keep === undefined) { try { keep = fs.statSync(file).mode & 0o777; } catch { keep = undefined; } }
    step = "open";
    fd = fs.openSync(temp, "wx", keep ?? 0o644);
    created = true;
    step = "write";
    const bytes = Buffer.isBuffer(data) ? data : Buffer.from(String(data), "utf8");
    let at = 0;
    while (at < bytes.length) at += fs.writeSync(fd, bytes, at, bytes.length - at);
    step = "fsync";
    fs.fsyncSync(fd);
    step = "close";
    const closing = fd; fd = undefined;
    fs.closeSync(closing);
    step = "rename";
    fs.renameSync(temp, file);
    created = false;
  } catch (error) {
    if (fd !== undefined) { try { fs.closeSync(fd); } catch {  } }
    if (created) { try { fs.rmSync(temp, { force: true }); } catch {  } }
    throw error instanceof AtomicWriteError ? error : new AtomicWriteError(step, file, error);
  }
  let dirFd;
  try { dirFd = fs.openSync(dir, "r"); fs.fsyncSync(dirFd); } catch {  } finally { if (dirFd !== undefined) { try { fs.closeSync(dirFd); } catch {  } } }
}

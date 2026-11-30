import nodeFs from "node:fs";
import path from "node:path";

export const PREVIOUS_SUFFIX = ".previous";
export const STAGING_SUFFIX = ".staging";

export const previousPathOf = (destination) => `${destination}${PREVIOUS_SUFFIX}`;
export const stagingPathOf = (destination) => `${destination}${STAGING_SUFFIX}`;

const exists = (fs, file) => {
  if (typeof fs.lstatSync !== "function") return fs.existsSync(file);
  try { fs.lstatSync(file); return true; } catch (error) { if (error?.code === "ENOENT") return false; throw error; }
};

/**
 * Swap `staging` into `destination`, then `verify(destination)` runs.
 *
 * With a `previous` path: the old destination is parked there ONLY until verification passes, then deleted
 * (never retained as a rollback copy). Any failure removes the new copy and renames the parked copy back,
 * so the fixed path is never left empty and no `.previous` remains either way. Renames only.
 * @returns {{destination: string, previous: null}} previous is always null: no copy is retained.
 *
 * With `previous: null` (NO park of any kind): the old destination is removed and `staging` is renamed
 * over the fixed path. Any failure removes the new (absent or partial) copy and the staging copy and
 * rethrows; the old copy is NOT restored, the user reinstalls from an older build.
 */
export function swapInPlace({ staging, destination, previous = null, verify = () => {}, fs = nodeFs }) {
  if (previous === null) return replaceWithoutBackup({ staging, destination, verify, fs });
  if (previous === destination || staging === destination || staging === previous) throw new Error("swapInPlace needs three distinct paths");
  let movedAside = false;
  try {
    if (exists(fs, destination)) {
      if (exists(fs, previous)) fs.rmSync(previous, { recursive: true, force: true });
      fs.renameSync(destination, previous);
      movedAside = true;
    }
    fs.renameSync(staging, destination);
    verify(destination);
  } catch (error) {
    try { fs.rmSync(destination, { recursive: true, force: true }); } catch {  }
    if (movedAside && exists(fs, previous)) fs.renameSync(previous, destination);
    try { fs.rmSync(staging, { recursive: true, force: true }); } catch {  }
    throw error;
  }
  try { if (movedAside) fs.rmSync(previous, { recursive: true, force: true }); } catch {  }
  try { fs.rmSync(previousPathOf(destination), { recursive: true, force: true }); } catch {  }
  return { destination, previous: null };
}

function replaceWithoutBackup({ staging, destination, verify, fs }) {
  if (staging === destination) throw new Error("swapInPlace needs distinct staging and destination paths");
  try {
    if (exists(fs, destination)) fs.rmSync(destination, { recursive: true, force: true });
    fs.renameSync(staging, destination);
    verify(destination);
  } catch (error) {
    try { fs.rmSync(destination, { recursive: true, force: true }); } catch {  }
    try { fs.rmSync(staging, { recursive: true, force: true }); } catch {  }
    throw error;
  }
  try { fs.rmSync(previousPathOf(destination), { recursive: true, force: true }); } catch {  }
  return { destination, previous: null };
}

export function replaceFileInPlace(from, destination, { fs = nodeFs } = {}) {
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  const staging = stagingPathOf(destination);
  fs.rmSync(staging, { force: true });
  fs.copyFileSync(from, staging);
  swapInPlace({ staging, destination, previous: null, fs });
  return destination;
}

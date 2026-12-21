import { realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const real = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };

/** True when this module is the script node was started with, including through a symlink (pnpm's node_modules links). */
export function invokedDirectly(metaUrl, argv1 = process.argv[1]) {
  return Boolean(argv1) && real(argv1) === real(fileURLToPath(metaUrl));
}

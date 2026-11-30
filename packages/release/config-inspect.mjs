import { loadReleaseConfigSync } from "./release-config.mjs";

export function inspectReleaseConfig(file) {
  return loadReleaseConfigSync(file);
}

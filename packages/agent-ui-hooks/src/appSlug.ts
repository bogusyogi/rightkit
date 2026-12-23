import { hostAppName } from "./appName.js";

/**
 * The host's product name as an identifier, for storage keys, native event names and file names.
 * Read at call time: a host sets its name after the package modules load.
 */
export function hostAppSlug(): string {
  return hostAppName()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-");
}

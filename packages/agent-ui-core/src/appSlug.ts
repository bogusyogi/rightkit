import { hostAppName } from "./appName.js";

/**
 * The host's product name as the engine and the host spell it in wire labels, link schemes and
 * storage keys. Read at call time: a host sets its name after the package modules load.
 */
export function hostAppSlug(): string {
  return hostAppName()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-");
}

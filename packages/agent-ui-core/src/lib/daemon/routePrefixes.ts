import { DAEMON_OPENAPI_OPERATIONS } from "../generated/daemon-openapi.js";

/** The first path segment of every route the engine declares: what a dev server forwards to the daemon. */
export const DAEMON_ROUTE_PREFIXES: readonly string[] = [
  ...new Set(DAEMON_OPENAPI_OPERATIONS.map((operation) => `/${operation.path.split("/")[1]}`)),
].sort();

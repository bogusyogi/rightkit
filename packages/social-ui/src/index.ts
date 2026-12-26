// Root entry: the operator data layer, hooks and shell seam. Screens and components are not exported (a host
// keeps its own). Mock modules are not exported from the root: they load only through `./data` selectDataSource,
// behind the dev/QA guard. Every module is also importable directly by subpath, e.g. `<package>/lib/foo`.

export * from "./appName.js";
export * from "./data/derive.js";
export * from "./data/draftRules.js";
export * from "./data/engine/engineDataSource.js";
export * from "./data/engine/errors.js";
export * from "./data/engine/mapping.js";
export * from "./data/engine/protocol.js";
export * from "./data/money.js";
export * from "./data/platforms.js";
export * from "./data/time.js";
export * from "./data/types.js";
export * from "./hooks/useAsync.js";
export * from "./lib/host.js";
export * from "./lib/shell.js";

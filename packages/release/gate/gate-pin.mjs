// The oldest RustRight gate the door runs: `gate version` must report this version or a later one. No commit and no
// file digest is compared (gate v0.6 migration S4).
export const MIN_GATE_VERSION = "0.5.0";
// The gate commit the hosted workflow generators fetch (packages/ci/manifest.mjs and the Go CLI policy). The door no longer reads it.
export const GATE_COMMIT = "a29ce6bd5e55f1f4ac2633b27d38afd79e62393a";

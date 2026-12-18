// The oldest RustRight gate the door runs: `gate version` must report this version or a later one. No commit and no
// file digest is compared (gate v0.6 migration S4).
export const MIN_GATE_VERSION = "0.6.5";
// The gate commit the hosted workflow generators fetch (packages/ci/manifest.mjs and the Go CLI policy). The door no longer reads it.
export const GATE_COMMIT = "2b27ad5eaf4f4f121ef7e0da36b5e36b7b9d01e9";

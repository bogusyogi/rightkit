// The oldest RustRight gate the door runs: `gate version` must report this version or a later one. No commit and no
// file digest is compared (gate v0.6 migration S4).
export const MIN_GATE_VERSION = "0.6.5";
// The gate commit the hosted workflow generators fetch (packages/ci/manifest.mjs and the Go CLI policy). The door no longer reads it.
export const GATE_COMMIT = "b4b51e87d0a541132c51ec1d7b1ce42fa8a1273a";

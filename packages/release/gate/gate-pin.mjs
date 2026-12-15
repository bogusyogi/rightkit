// The one RustRight gate the door runs: the commit `gate version` must report (bogusyogi/orthic#36 RK-01).
// Both hosted workflow generators must pin this exact commit (packages/ci/manifest.mjs and the Go CLI policy).
export const GATE_COMMIT = "8fd7d9d32d0c9b6383c7b32786444aab8892ed9f";

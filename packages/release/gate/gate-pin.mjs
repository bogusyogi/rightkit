// The one RustRight gate the door runs: the commit `gate version` must report (bogusyogi/orthic#36 RK-01).
// Both hosted workflow generators must pin this exact commit (packages/ci/manifest.mjs and the Go CLI policy).
export const GATE_COMMIT = "2b4e86a265c54dad2fd7fe819e507c246917efff";

// The one RustRight gate the door runs: the commit `gate version` must report (bogusyogi/orthic#36 RK-01).
// Both hosted workflow generators must pin this exact commit (packages/ci/manifest.mjs and the Go CLI policy).
export const GATE_COMMIT = "631b845e432903cc833c93da9b39ed983a13ee3a";

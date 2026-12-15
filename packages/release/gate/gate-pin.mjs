// The one RustRight gate the door runs: the commit `gate version` must report (bogusyogi/orthic#36 RK-01).
// Both hosted workflow generators must pin this exact commit (packages/ci/manifest.mjs and the Go CLI policy).
export const GATE_COMMIT = "acbdad618f2c127a2d72324aace78da5885bb453";

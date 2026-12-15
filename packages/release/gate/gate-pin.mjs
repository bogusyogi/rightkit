// The one RustRight gate the door runs: the commit `gate version` must report (bogusyogi/orthic#36 RK-01).
// Both hosted workflow generators must pin this exact commit (packages/ci/manifest.mjs and the Go CLI policy).
export const GATE_COMMIT = "a57f773aae4b89c689c6ff07c24011565c5cae84";

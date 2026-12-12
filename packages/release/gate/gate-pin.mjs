// The one RustRight gate the door runs: the commit `gate version` must report (bogusyogi/orthic#36 RK-01).
// packages/ci/manifest.mjs builds the same commit on hosted runners (RUSTRIGHT_GATE.commit); a test holds the two equal.
// Move it in one place with that test when the gate moves.
export const GATE_COMMIT = "fbd696b0269d4a2ec849937981da767ee2ea1697";

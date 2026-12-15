// Synthetic verifier inputs only. These records never establish that Cargo ran, that a regression case passed
// or that a substituted executable was refused. The native jobs produce the real ones.
import { engineCases } from "../gate-regressions.mjs";
import { OWNER_STEP } from "../hosted/gate-owner-step.mjs";

export function syntheticRegressionReplay({ platform, executable }) {
  const phase = (digit, features) => ({ owner: "synthetic/rk_archive_probe/" + OWNER_STEP, job: "job-" + digit, features,
    key: digit.repeat(64), library: digit.repeat(64), commit: digit.repeat(40) });
  const substituted = ["0", "1"].map((digit) => digit.repeat(64)).find((digest) => digest !== executable);
  return {
    cargo: { producer: "c".repeat(40), archive: "d".repeat(64), cold: phase("1", []), changed: phase("2", ["alternate"]) },
    regressions: engineCases(platform),
    substituted,
  };
}

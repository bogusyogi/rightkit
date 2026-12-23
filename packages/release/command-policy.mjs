// What a right-release command line may do on a host, read from the one command table (command-table.mjs). Nothing here is a hook: the CLI calls it before it
// dispatches, and tests call it with a real `gate stored` reply. The same parse serves both, so what is judged is what runs (last flag cannot differ from first).
import { COMMAND_TABLE, POLICY_TIERS } from "./command-table.mjs";

// Options that name one value. Given twice with two values, the command line says two things; the CLI refuses it rather than let a reader take the first
// and a parser the last.
export const SINGLE_VALUE_FLAGS = Object.freeze(["--platform", "--stage", "--tier", "--config", "--release", "--commit", "--target", "--workspace", "--app", "--app-root", "--repo", "--marketing-version", "--build-number"]);

export function flagValues(argv, name) {
  const values = [];
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === name) { values.push(argv[i + 1] ?? ""); i += 1; }
    else if (argv[i].startsWith(`${name}=`)) values.push(argv[i].slice(name.length + 1));
  }
  return values;
}

/** A message when a single-value option is given with different values, else null. */
export function conflictingFlags(argv) {
  for (const name of SINGLE_VALUE_FLAGS) {
    const values = flagValues(argv, name);
    if (new Set(values).size > 1) return `${name} is given ${values.length} times with different values (${values.map((v) => JSON.stringify(v)).join(", ")}); name it once`;
  }
  return null;
}

const platformOf = (argv) => flagValues(argv, "--platform")[0] ?? null;
const isDesktop = (argv) => ["mac", "win"].includes(platformOf(argv));

// Host publication is only defined for a selected desktop seal. This is a
// request shape, never authority to upload without a current gate answer.
export function desktopPublication(argv) {
  const release = flagValues(argv, "--release")[0];
  return ["upload", "publish-update"].includes(argv[0]) && isDesktop(argv)
    && ["patch", "update"].includes(flagValues(argv, "--tier")[0])
    && /^[A-Za-z0-9][A-Za-z0-9._+-]{0,150}-[a-f0-9]{8}$/.test(release ?? "");
}

// TestFlight groups of a build App Store Connect already holds: no artifact is uploaded and no sealed release is named.
export function iosExistingBuild(argv) {
  return argv[0] === "upload" && platformOf(argv) === "ios"
    && flagValues(argv, "--release").length === 0
    && flagValues(argv, "--marketing-version").length > 0 && flagValues(argv, "--build-number").length > 0;
}

// Options that never take a value, so a help word after one of them is not that value.
const BOOLEAN_OPTIONS = new Set(["--dry-run", "--json", "--no-upload", "--no-sign", "--sign", "--notarize", "--apply", "--delete", "--force", "--check", "--all", "--skip-checks", "--web", "--list", "--internal-only", "--make-internal-only"]);
/**
 * Whether -h / --help asks right-release for help: first, directly after the command or its subcommand, or last and not an option's value.
 * Anywhere else it belongs to the command or to the suite after "--", and every guard still applies.
 */
export function asksForHelp(argv) {
  const own = argv.includes("--") ? argv.slice(0, argv.indexOf("--")) : argv;
  return own.some((word, i) => {
    if (word !== "-h" && word !== "--help") return false;
    if (i <= 2 && own.slice(0, i).every((before) => !before.startsWith("-"))) return true;
    const before = own[i - 1];
    return i === own.length - 1 && (!before.startsWith("-") || before.includes("=") || BOOLEAN_OPTIONS.has(before));
  });
}

/** { command, tier, reason } for a command line, or tier null with a problem when the command is not in the table. */
export function classifyCommand(argv) {
  const [first] = argv;
  if (!first) return { command: null, tier: POLICY_TIERS.readOnly, reason: "no command: help" };
  if (first.startsWith("-")) return ["-h", "--help", "-v", "--version"].includes(first)
    ? { command: first, tier: POLICY_TIERS.readOnly, reason: "help or version" }
    : { command: first, tier: POLICY_TIERS.gateOnly, reason: "option-first form is the build" };
  const entry = COMMAND_TABLE[first];
  if (!entry) return { command: first, tier: null, problem: `${first} is not in the command table` };
  const tier = entry[1];
  const hold = (t, reason) => ({ command: first, tier: t, reason });
  if (desktopPublication(argv)) return hold(POLICY_TIERS.hostAdmitted, "selected desktop seal requires gate, signing and installed QA verification");
  if (iosExistingBuild(argv)) return hold(POLICY_TIERS.hostAdmitted, "TestFlight groups of an existing build require the gate");
  switch (first) {
    case "ship":
      if (!argv.includes("--no-upload") && !argv.includes("--dry-run")) return hold(POLICY_TIERS.hostRefusedLiveUpload, "ship --no-upload first, then upload the selected desktop seal with an explicit tier");
      return isDesktop(argv) ? hold(POLICY_TIERS.hostAdmitted, "ship --no-upload on mac|win signs only what the gate stored") : hold(POLICY_TIERS.gateOnly, "ship for another platform builds");
    case "package":
      return isDesktop(argv) ? hold(POLICY_TIERS.hostAdmitted, "the sign half: no compiler, input is gate stored") : hold(POLICY_TIERS.gateOnly, "package for this platform still builds");
    case "qa":
      return flagValues(argv, "--stage")[0] === "installed" ? hold(POLICY_TIERS.hostAdmitted, "installed QA opens only the sealed release") : hold(POLICY_TIERS.gateOnly, "this QA stage runs the build");
    case "build":
      return argv.includes("--web") ? hold(POLICY_TIERS.gateOnly, "web build") : hold(tier, "table");
    case "publish": {
      const rest = argv.slice(1);
      if ((rest[0] === "cargo" || rest[0] === "npm") && (rest.includes("--dry-run") || rest.includes("--qualify-only"))) return hold(POLICY_TIERS.readOnly, "a dry run uploads nothing");
      return hold(POLICY_TIERS.hostRefusedLiveUpload, "publish uploads");
    }
    case "addon":
      if (argv[1] === "build") return hold(POLICY_TIERS.gateOnly, "addon build compiles");
      if (argv[1] === "upload") return hold(POLICY_TIERS.hostRefusedLiveUpload, "addon upload uploads");
      return hold(tier, "table");
    case "linux-publish":
      return argv[1] === "presign" ? hold(POLICY_TIERS.readOnly, "presign prints a download URL and uploads nothing") : hold(tier, "table");
    default:
      return hold(tier, "table");
  }
}

/**
 * Whether a host may run this command line now. `stored` is the answer of readGateStored for the commit (a real `gate stored`): a host-admitted command
 * needs passing class A and tests. Desktop upload also requires a matching commit and stored producer outputs.
 */
export function commandAdmission(argv, { stored = null } = {}) {
  const conflict = conflictingFlags(argv);
  if (conflict) return { allowed: false, tier: null, why: conflict };
  const verdict = classifyCommand(argv);
  if (!verdict.tier) return { allowed: false, tier: null, why: verdict.problem };
  const { tier } = verdict;
  if (tier === POLICY_TIERS.readOnly || tier === POLICY_TIERS.hostLocalUtility) return { allowed: true, tier, why: verdict.reason };
  if (tier === POLICY_TIERS.hostRefusedLiveUpload) return { allowed: false, tier, why: verdict.reason };
  if (tier === POLICY_TIERS.gateOnly) return { allowed: false, tier, why: `${verdict.reason}: it runs inside a gate step, never directly on a host` };
  const ok = stored?.ok === true && stored.reply?.class_a === "pass" && stored.reply?.tests_status === "pass";
  if (ok && desktopPublication(argv)) {
    const { commit, build_digest, test_digest } = stored.reply;
    const release = flagValues(argv, "--release")[0];
    if (!/^[a-f0-9]{40}$/.test(commit ?? "") || !release.endsWith("-" + commit.slice(0, 8))
      || ![build_digest, test_digest].every((digest) => /^[a-f0-9]{64}$/.test(digest ?? ""))
      || !stored.entries?.length) {
      return { allowed: false, tier, why: "desktop publication needs the selected commit's stored outputs, build and test digests" };
    }
  }
  return ok ? { allowed: true, tier, why: verdict.reason } : { allowed: false, tier, why: `the gate holds no passing class A and tests for this commit (${(stored?.problems ?? ["no gate answer"]).slice(0, 2).join("; ")})` };
}

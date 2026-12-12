// What `rightkit-gate check` answers itself, with no gate asked (bogusyogi/orthic#36 RK-01, moved out of legacy-main.mjs so
// the entry does not need the old controller to read it): the rule list, and a --rule-tier that is not a tier. Neither
// checks a commit. Every other `check` goes to the RustRight gate (orthic#36 proposal 127).

// A bad --rule-tier is refused before any snapshot or lock is taken, so a refused call changes no state (rightkit#2228).
export function ruleTierProblem(args, option) {
  if (args.filter((arg) => arg === "--rule-tier").length > 1 || (args.includes("--rule-tier") && option("--rule-tier") === undefined)) return "rightkit-gate: check requires exactly one value for --rule-tier";
  const requestedTier = option("--rule-tier") ?? "compile";
  return ["compile", "release"].includes(requestedTier) ? null : `rightkit-gate: check --rule-tier must be compile or release, not ${JSON.stringify(requestedTier)}`;
}

export function checkAnsweredWithoutGate(args) {
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  return args.includes("--list") || ruleTierProblem(args, option) !== null;
}

/**
 * `rightkit-gate check ...` and `right-release check ...`, with `args` what follows `check`. `check --list` prints the app rule
 * list and a bad `--rule-tier` is a usage error; neither asks a gate. Everything else is `--to check` at the door, with `--repo`
 * the app directory unless the caller named one. Returns the exit code.
 */
export async function runCheck(args, { cwd = process.cwd(), repo = null } = {}) {
  if (checkAnsweredWithoutGate(args)) {
    const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
    const problem = ruleTierProblem(args, option);
    if (problem) { console.error(problem); return 2; }
    const { main } = await import("../app-check.mjs");
    return main(args, { label: "check", cwd });
  }
  const { runGoDoor } = await import("./go-door.mjs");
  const named = args.some((a) => a === "--repo" || a.startsWith("--repo="));
  return runGoDoor(["--to", "check", ...args, ...(repo && !named ? ["--repo", repo] : [])], { cwd });
}

// What `rightkit-gate check` answers itself, with no gate asked (bogusyogi/orthic#36 RK-01, moved out of legacy-main.mjs so
// the entry does not need the old controller to read it): the rule list, and a --rule-tier that is not a tier. Neither
// checks a commit. Every other `check` goes to the RustRight gate (orthic#36 proposal 127).

// A bad --rule-tier is refused before any snapshot or lock is taken, so a refused call changes no state (rightkit#2228).
export function ruleTierProblem(args, option) {
  if (args.filter((arg) => arg === "--rule-tier").length > 1 || (args.includes("--rule-tier") && option("--rule-tier") === undefined)) return "rightkit-gate: check requires exactly one value for --rule-tier";
  const requestedTier = option("--rule-tier") ?? "compile";
  // The door's own sentence (go-door.mjs runGoDoor): the Go gate runs one Class A for the commit, the compile tier.
  if (requestedTier === "release") return "rightkit-gate: --rule-tier release is not supported by the door: the Go gate runs one Class A for the commit, the compile tier; nothing ran";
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
  // --config and --app-root only say where the app is (app-check.mjs appDirectory); the door takes that as --repo, so they are
  // read here, turned into the directory and not passed on (the door refuses a flag it does not take).
  const { rest, located } = withoutAppLocation(args);
  const named = rest.some((a) => a === "--repo" || a.startsWith("--repo="));
  let app = repo;
  if (!app && located) app = (await import("../app-check.mjs")).appDirectory(args, cwd);
  return runGoDoor(["--to", "check", ...rest, ...(app && !named ? ["--repo", app] : [])], { cwd });
}

/** `args` without --config and --app-root (either spelling, with their values); `located` says whether either was there. */
export function withoutAppLocation(args) {
  const rest = [];
  let located = false;
  for (let i = 0; i < args.length; i += 1) {
    const a = String(args[i]);
    const flag = a.includes("=") ? a.slice(0, a.indexOf("=")) : a;
    if (flag !== "--config" && flag !== "--app-root") { rest.push(args[i]); continue; }
    located = true;
    if (flag === a) i += 1;
  }
  return { rest, located };
}

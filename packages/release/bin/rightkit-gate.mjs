#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runGoDoor, wantsGoGate } from "../gate/go-door.mjs";
import { runCheck } from "../gate/check-args.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
// The old gate's subcommands that were removed with it (bogusyogi/orthic#36 RK-02). Each is 2 with nothing started.
const REMOVED = Object.freeze({
  stage: "publication is staged and admitted from the gate's own stored output (right-release publish, RK-03)",
  clippy: "Clippy runs as a step of `rightkit-gate --to check` or `--to compile`",
  "candidate-receipt": "the gate's own result is the record; there is no separate candidate receipt command",
  snapshot: "the RustRight gate keeps its own copy of the commit",
  "env-digest": "the RustRight gate keys its own cache",
  "live-scans": "the RustRight gate runs the scans as steps of `--to check`",
});
const USAGE = "usage: rightkit-gate --to check|compile|ci [--repo <dir>] [--commit <sha>] [--workspace <id>]... | rightkit-gate check [--list | --rule-tier compile|release] | rightkit-gate install-hook | --version | --help";
const packageVersion = () => JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
// R1-R3: every `--to` door stage goes exclusively to the RustRight Go gate. `check` is `--to check` (orthic#36 proposal
// 127), except the two forms that check no commit: `check --list` prints the rule list and a `--rule-tier` that is not a
// tier is a usage error; those run no Class A. `install-hook`, `--version` and `--help` need no gate. Anything else is
// 2 with the usage and nothing started.
if (invokedDirectly) {
  const argv = process.argv.slice(2);
  if (argv[0] === "check") process.exit(await runCheck(argv.slice(1)));
  if (argv.includes("--to") || argv.some((a) => a.startsWith("--to=")) || wantsGoGate(argv)) process.exit(runGoDoor(argv));
  if (argv[0] === "install-hook") {
    const { runInstallHookCommand } = await import("../gate/install-hook-command.mjs");
    process.exit(await runInstallHookCommand());
  }
  if (argv[0] === "--version" || argv[0] === "-v") { console.log(packageVersion()); process.exit(0); }
  if (argv[0] === "--help" || argv[0] === "-h") { console.log(USAGE); process.exit(0); }
  if (Object.hasOwn(REMOVED, argv[0] ?? "")) console.error(`rightkit-gate: ${argv[0]} was removed with the old gate: ${REMOVED[argv[0]]}; nothing ran\n${USAGE}`);
  else console.error(`rightkit-gate: ${argv.length ? JSON.stringify(argv[0]) : "no command"} is not a command of the door; nothing ran\n${USAGE}`);
  process.exit(2);
}

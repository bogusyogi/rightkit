#!/usr/bin/env node
// Installs the shared-checkout git hooks of scripts/hooks into this checkout's .git/hooks (bogusyogi/rightkit#2086). Idempotent; it refuses to
// overwrite a hook it did not write.
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";

const MARK = "# rightkit scripts/hooks";
const top = execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
const hooksDir = path.resolve(top, execFileSync("git", ["rev-parse", "--git-path", "hooks"], { cwd: top, encoding: "utf8" }).trim());
fs.mkdirSync(hooksDir, { recursive: true });
for (const name of ["commit-msg"]) {
  const target = path.join(hooksDir, name);
  const body = `#!/bin/sh\n${MARK}\nexec node "$(git rev-parse --show-toplevel)/scripts/hooks/${name}.mjs" "$@"\n`;
  if (fs.existsSync(target) && !fs.readFileSync(target, "utf8").includes(MARK)) { console.error(`install: ${target} exists and was not written by this installer; left as is`); process.exitCode = 1; continue; }
  fs.writeFileSync(target, body, { mode: 0o755 });
  console.log(`install: ${name} -> ${target}`);
}

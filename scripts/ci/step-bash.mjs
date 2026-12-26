// The bash the CI script tests run a workflow step with. On Windows a bare `bash` can be WSL's, which reads no Windows path; the
// hosted runners' `shell: bash` is Git's, so the tests take the one that belongs to the git on PATH.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
export function stepBash(platform = process.platform) {
  if (platform !== "win32") return "bash";
  const libexec = spawnSync("git", ["--exec-path"], { encoding: "utf8", windowsHide: true }).stdout?.trim();
  if (!libexec) throw new Error("git is not on PATH, so its bash cannot be found");
  const bash = path.resolve(libexec, "..", "..", "..", "bin", "bash.exe");
  if (!fs.existsSync(bash)) throw new Error(`Git's bash is not at ${bash}`);
  return bash;
}
/** The folder of the jq that Git's bash finds, as Windows names it: Git's bash also looks in the user's own bin folder, which a step run with another HOME loses. */
export function stepJqFolder(platform = process.platform) {
  if (platform !== "win32") return null;
  const found = spawnSync(stepBash(), ["-c", 'jq=$(command -v jq) && cygpath -w "$(dirname "$jq")"'], { encoding: "utf8", windowsHide: true });
  return found.status === 0 ? found.stdout.trim() : null;
}

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defaultSpawn } from "../deterministic-scans.mjs";
import { installHook } from "./install-hook.mjs";

// `right-release hooks install` and `rightkit-gate install-hook`: retire the git hooks an earlier release wrote and add the agent hook.
// It needs no gate, so it calls installHook directly instead of going through gate/legacy-main.mjs.
export async function runInstallHookCommand({ cwd = process.cwd(), env = process.env, out = (m) => console.log(m), err = (m) => console.error(m), spawn = defaultSpawn } = {}) {
  const o = { spawn, exists: fs.existsSync, readFile: (f) => fs.readFileSync(f, "utf8"), writeFile: fs.writeFileSync, mkdir: fs.mkdirSync, chmod: fs.chmodSync, readdir: fs.readdirSync, out, err, cwd, env, platform: process.platform };
  const top = spawn("git", ["rev-parse", "--show-toplevel"], { cwd });
  const toplevel = !top || top.error || top.status !== 0 ? "" : String(top.stdout ?? "").trim();
  if (!toplevel) { err("rightkit-gate: not inside a git repository"); return 2; }
  return await installHook(o, path.resolve(toplevel));
}

const sameFile = (a, b) => (process.platform === "win32" ? a.toLowerCase() === b.toLowerCase() : a === b);
if (process.argv[1] && sameFile(path.resolve(process.argv[1]), fileURLToPath(import.meta.url))) process.exitCode = await runInstallHookCommand();

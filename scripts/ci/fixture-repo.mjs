// Repositories for the tests of the publish scripts. The same first commit is made once per test process and copied: a Windows host
// scans every program start, and each repository took four.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const made = [];
process.once("exit", () => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const folder = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-fixture-repo-")); made.push(dir); return dir; };

export function git(cwd, args) {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
}

/** The commit HEAD is on, from the files git just wrote. */
function head(dir) {
  const read = (name) => fs.readFileSync(path.join(dir, ".git", ...name.split("/")), "utf8").trim();
  const at = read("HEAD");
  return at.startsWith("ref: ") ? read(at.slice(5)) : at;
}

/** Writes files into the repository and commits everything in it on the current branch; returns the new commit. */
export function commit(dir, files, message = "change") {
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  // Git for Windows would store CRLF as LF; the fixtures are stored as written on every system.
  git(dir, ["-c", "core.autocrlf=false", "add", "-A"]);
  git(dir, ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "-c", "maintenance.auto=false", "commit", "-q", "-m", message]);
  return head(dir);
}

const first = new Map();
/** A new repository on branch main with one commit of `files`, in a folder of its own. */
export function repo(files) {
  const key = JSON.stringify(files);
  if (!first.has(key)) {
    const dir = folder();
    git(dir, ["init", "-q", "-b", "main"]);
    first.set(key, { dir, sha: commit(dir, files, "base") });
  }
  const { dir: from, sha } = first.get(key);
  const dir = folder();
  fs.cpSync(from, dir, { recursive: true, preserveTimestamps: true });
  return { dir, sha };
}

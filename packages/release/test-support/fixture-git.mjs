// The git commands a fixture repository begins with, without starting git: Windows scans every program start.
import { appendFileSync, cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "../background-process.mjs";

const templates = new Map();

function template(args) {
  // git reads the default branch and more from these files, and some tests change them.
  const key = JSON.stringify([args, process.env.HOME, process.env.GIT_CONFIG_GLOBAL, process.env.GIT_CONFIG_NOSYSTEM]);
  if (!templates.has(key)) {
    const dir = mkdtempSync(path.join(os.tmpdir(), "rk-git-template-"));
    process.once("exit", () => rmSync(dir, { recursive: true, force: true }));
    execFileSync("git", args, { cwd: dir, stdio: ["ignore", "ignore", "pipe"] });
    templates.set(key, path.join(dir, ".git"));
  }
  return templates.get(key);
}

const quoted = (value) => `"${value.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;

/** Does `git ...args` in `dir` and returns true when it is a plain first `init`, a new `config` value or a new remote; otherwise does
 * nothing and returns false, and the caller starts git. */
export function withoutGit(dir, args) {
  const [command, ...rest] = args;
  const own = path.join(dir, ".git"), file = path.join(own, "config");
  if (command === "init") {
    if (existsSync(own) || !existsSync(dir) || !/^( -q| -b [\w-]+| --initial-branch [\w-]+)*$/.test(["", ...rest].join(" "))) return false;
    cpSync(template(args), own, { recursive: true });
    return true;
  }
  if (!existsSync(file) || rest.some((value) => /[\r\n]/.test(value))) return false;
  const text = readFileSync(file, "utf8");
  if (command === "config" && rest.length === 2) {
    const m = /^([a-z]+)\.([a-z]+)$/i.exec(rest[0]);
    if (!m || new RegExp(`^\\s*${m[2]}\\s*=`, "im").test(text)) return false;
    appendFileSync(file, `[${m[1]}]\n\t${m[2]} = ${quoted(rest[1])}\n`);
    return true;
  }
  if (command === "remote" && rest.length === 3 && rest[0] === "add" && /^[\w-]+$/.test(rest[1]) && !text.includes(`[remote "${rest[1]}"]`)) {
    appendFileSync(file, `[remote "${rest[1]}"]\n\turl = ${quoted(rest[2])}\n\tfetch = +refs/heads/*:refs/remotes/${rest[1]}/*\n`);
    return true;
  }
  return false;
}

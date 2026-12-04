#!/usr/bin/env node
// git commit-msg hook for the shared RightKit checkout (bogusyogi/rightkit#2086). One chat's local commit that fails G28 (no issue cited, no
// `Contract:` line for a code change, or a contract section that does not exist) blocks every other chat's gate run on the same checkout, because
// Class A judges every commit between origin/main and HEAD. This hook refuses such a commit before it lands, with the same rule Class A applies
// (app-check.mjs commitMessageProblems). Install: node scripts/hooks/install.mjs. `git commit-tree` does not run hooks; Class A still judges it.
import fs from "node:fs";
import { execFileSync } from "node:child_process";
import { commitMessageProblems } from "../../packages/release/app-check.mjs";

const git = (args, opts = {}) => execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], maxBuffer: 1 << 28, ...opts });
const file = process.argv[2];
if (!file) { console.error("commit-msg: git passes the message file as the first argument"); process.exit(2); }
// Git strips comment lines after the hook; judge the message as it will be stored.
const message = fs.readFileSync(file, "utf8").split(/\r?\n/).filter((line) => !line.startsWith("#")).join("\n").trim();
const files = git(["diff", "--cached", "--name-only", "-z", "--no-renames"]).split("\0").filter(Boolean);
const readContract = (path) => { try { return git(["show", `:${path}`]); } catch { try { return git(["show", `HEAD:${path}`]); } catch { return null; } } };
const problems = commitMessageProblems({ message, files, readContract });
if (problems.length === 0) process.exit(0);
console.error("commit-msg: refused (G28, the rule Class A applies to every commit on this shared checkout; rightkit#2086):");
for (const p of problems) console.error(`  - ${p.problem}\n    fix: ${p.fix}`);
process.exit(1);

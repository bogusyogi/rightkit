// Repositories for the tests of the publish scripts. Their commits are written as git's own objects, without starting git: a Windows
// host scans every program start, and these tests make hundreds of commits. git reads them all, and fixture-repo.test.mjs has it check them.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { deflateSync } from "node:zlib";

const made = [];
process.once("exit", () => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

export function git(cwd, args) {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
}

/** Where a loose object lies in the repository. */
export const objectFile = (dir, sha) => path.join(dir, ".git", "objects", sha.slice(0, 2), sha.slice(2));

function writeObject(dir, type, body) {
  const data = Buffer.concat([Buffer.from(`${type} ${body.length}\0`), body]);
  const sha = createHash("sha1").update(data).digest("hex");
  const file = objectFile(dir, sha);
  if (!fs.existsSync(file)) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, deflateSync(data, { level: 1 }));
  }
  return sha;
}

/** Writes the tree of `files` (path below this folder -> text) and returns its sha. */
function writeTree(dir, files) {
  const folders = new Map();
  const entries = [];
  for (const [file, text] of files) {
    const cut = file.indexOf("/");
    if (cut < 0) { entries.push({ name: file, mode: "100644", sha: writeObject(dir, "blob", Buffer.from(text)) }); continue; }
    const name = file.slice(0, cut);
    if (!folders.has(name)) folders.set(name, new Map());
    folders.get(name).set(file.slice(cut + 1), text);
  }
  for (const [name, inside] of folders) entries.push({ name, mode: "40000", sha: writeTree(dir, inside) });
  // git orders entries by bytes, a folder as if its name ended in "/".
  const order = (entry) => Buffer.from(entry.mode === "40000" ? `${entry.name}/` : entry.name);
  entries.sort((a, b) => Buffer.compare(order(a), order(b)));
  return writeObject(dir, "tree", Buffer.concat(entries.flatMap(({ mode, name, sha }) => [Buffer.from(`${mode} ${name}\0`), Buffer.from(sha, "hex")])));
}

// Repository folder -> { branch, branches: Map name -> at, commits: Map sha -> at }, where at is { sha, files: Map path -> text }.
const repos = new Map();
const refFile = (dir, branch) => path.join(dir, ".git", "refs", "heads", ...branch.split("/"));
function setBranch(dir, branch, at) {
  fs.mkdirSync(path.dirname(refFile(dir, branch)), { recursive: true });
  fs.writeFileSync(refFile(dir, branch), `${at.sha}\n`);
  repos.get(dir).branches.set(branch, at);
  repos.get(dir).commits.set(at.sha, at);
}

/** Writes files into the repository (null removes one) and commits them on the current branch; returns the new commit. */
export function commit(dir, files, message = "change") {
  const state = repos.get(dir);
  const parent = state.branches.get(state.branch);
  const next = new Map(parent?.files);
  for (const [file, text] of Object.entries(files)) {
    const at = path.join(dir, file);
    if (text === null) { fs.rmSync(at); next.delete(file); continue; }
    fs.mkdirSync(path.dirname(at), { recursive: true });
    fs.writeFileSync(at, text);
    next.set(file, text);
  }
  const who = "test <test@example.invalid> 1700000000 +0000";
  const lines = [`tree ${writeTree(dir, next)}`, ...(parent ? [`parent ${parent.sha}`] : []), `author ${who}`, `committer ${who}`, "", message, ""];
  const sha = writeObject(dir, "commit", Buffer.from(lines.join("\n")));
  setBranch(dir, state.branch, { sha, files: next });
  return sha;
}

/** Goes to a branch, made at the current commit (or at `from`, a commit of a branch) when it is new; the folder then holds its files. */
export function checkout(dir, branch, from = null) {
  const state = repos.get(dir);
  const now = state.branches.get(state.branch);
  if (!state.branches.has(branch)) {
    setBranch(dir, branch, from === null ? now : state.commits.get(from));
  }
  const next = state.branches.get(branch);
  for (const file of now.files.keys()) if (!next.files.has(file)) fs.rmSync(path.join(dir, file));
  for (const [file, text] of next.files) {
    if (now.files.get(file) === text) continue;
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  state.branch = branch;
  fs.writeFileSync(path.join(dir, ".git", "HEAD"), `ref: refs/heads/${branch}\n`);
}

/** A new repository on branch main with one commit of `files`, in a folder of its own. The same files give the same commit. */
export function repo(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-fixture-repo-"));
  made.push(dir);
  fs.mkdirSync(path.join(dir, ".git", "objects"), { recursive: true });
  fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
  fs.writeFileSync(path.join(dir, ".git", "HEAD"), "ref: refs/heads/main\n");
  fs.writeFileSync(path.join(dir, ".git", "config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tautocrlf = false\n");
  repos.set(dir, { branch: "main", branches: new Map(), commits: new Map() });
  return { dir, sha: commit(dir, files, "base") };
}

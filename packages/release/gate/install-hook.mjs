import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { FOREIGN_PRE_COMMIT, retireHooksIn } from "../hook-retirement.mjs";
const posix = (p) => String(p).replaceAll("\\", "/");
const text = (r) => String(r?.stdout ?? "");
const failed = (r) => !r || Boolean(r.error) || r.status !== 0;
const why = (r) => String(r?.error?.message ?? r?.stderr ?? "").trim().split(/\r?\n/).slice(-3).join(" | ");

// Resolve with Node so Bash, PowerShell and cmd use the same tracked command.
// Only a project-relative package location may be embedded in shell input.
export function updateAgentHook(settings, prefix = "") {
  if ((prefix && !/^(?:[\w@.-][\w@. -]*\/)+$/.test(prefix)) || prefix.split("/").includes("..")) {
    throw new Error("RightKit hook must be inside the project");
  }
  const file = prefix + "node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs";
  const command = 'node -e "require(require(\'node:path\').join(process.env.CLAUDE_PROJECT_DIR, \'' + file + '\'))"';
  const pre = settings.hooks?.PreToolUse ?? [];
  const legacy = /^node (?:[\w@+./=-]*node_modules\/@rightkit\/release\/bin\/rightkit-agent-hook\.mjs|"(?:\$\{CLAUDE_PROJECT_DIR\}\/)?[^"]*node_modules\/@rightkit\/release\/bin\/rightkit-agent-hook\.mjs")$/;
  const existing = pre.filter((entry) => entry.matcher === "Bash")
    .flatMap((entry) => entry.hooks ?? [])
    .filter((hook) => hook.type === "command" && (hook.command === command || legacy.test(hook.command)));
  if (existing.length) {
    if (existing.every((hook) => hook.command === command)) return false;
    for (const hook of existing) hook.command = command;
  } else {
    settings.hooks = { ...(settings.hooks ?? {}), PreToolUse: [...pre, { matcher: "Bash", hooks: [{ type: "command", command }] }] };
  }
  return true;
}

export async function installHook(o, root) {
  const git = (...a) => o.spawn("git", a, { cwd: root });
  const ops = { readdir: o.readdir, readFile: o.readFile, lstat: o.lstat ?? fs.lstatSync, unlink: o.unlink ?? fs.unlinkSync, rename: o.rename ?? fs.renameSync, rmdir: o.rmdir ?? fs.rmdirSync };
  const done = [];
  const isRealDirectory = (dir) => { try { const stat = ops.lstat(dir); return stat.isDirectory() && !stat.isSymbolicLink(); } catch { return false; } };
  const label = (dir) => posix(path.relative(root, dir)) || ".";
  const retire = (dir, options) => {
    if (!isRealDirectory(dir)) return null;
    const result = retireHooksIn(dir, ops, options);
    for (const name of result.removed) done.push(`retired ${label(dir)}/${name}`);
    for (const name of result.restored) done.push(`restored ${label(dir)}/${name} from ${FOREIGN_PRE_COMMIT}`);
    if (result.removedDir) done.push(`removed the empty ${label(dir)}`);
    return result;
  };

  const hooksDir = path.join(root, ".githooks");
  retire(hooksDir, { scripts: true });
  const gitHooksResult = git("rev-parse", "--git-path", "hooks");
  const gitHooksDir = !failed(gitHooksResult) && text(gitHooksResult).trim() ? path.resolve(root, text(gitHooksResult).trim()) : null;
  const configured = git("config", "--local", "--get", "core.hooksPath");
  const hooksPath = failed(configured) ? "" : text(configured).trim();
  const seen = new Set([path.resolve(hooksDir)]);
  for (const dir of [gitHooksDir, hooksPath && hooksPath !== ".githooks" ? path.resolve(root, hooksPath) : null]) {
    if (!dir || seen.has(path.resolve(dir))) continue;
    seen.add(path.resolve(dir));
    retire(dir, { scripts: false });
  }

  let remaining = [];
  if (hooksPath === ".githooks") {
    if (isRealDirectory(hooksDir)) { try { remaining = [...o.readdir(hooksDir)].map(String).sort(); } catch { remaining = ["(unreadable)"]; } }
    else if (o.exists(hooksDir)) remaining = ["(not a plain directory)"];
    if (!remaining.length) {
      const unset = git("config", "--local", "--unset", "core.hooksPath");
      if (failed(unset)) { o.err(`rightkit-gate: git config --unset core.hooksPath failed: ${why(unset)}`); return 2; }
      done.push("unset core.hooksPath (was .githooks)");
    } else {
      done.push(`core.hooksPath stays .githooks: foreign file(s) remain there (${remaining.join(", ")}); the hooks in .git/hooks do not run while it is set`);
    }
  } else if (hooksPath) done.push(`core.hooksPath is ${JSON.stringify(hooksPath)}: left as it is`);
  if (!done.length) done.push("no git hook of RightKit's to retire");

  // Never serialize the installer's cache path or the distance to a sibling checkout.
  // Nested apps may own the dependency under their own project-relative directory.
  const bundled = posix(path.relative(root, fileURLToPath(new URL("../bin/rightkit-agent-hook.mjs", import.meta.url))));
  const prefix = bundled.split("node_modules/")[0];
  const localPrefix = bundled.includes("node_modules/") && !path.isAbsolute(bundled) &&
    !prefix.startsWith("../") && !o.exists(path.join(root, "node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs"))
    ? prefix : "";
  const settingsPath = path.join(root, ".claude", "settings.json");
  let settings = {};
  if (o.exists(settingsPath)) { try { settings = JSON.parse(o.readFile(settingsPath)); } catch { o.err("rightkit-gate: .claude/settings.json is not JSON; the agent hook was not added"); settings = null; } }
  if (settings) {
    if (!updateAgentHook(settings, localPrefix)) done.push(".claude/settings.json agent hook already present");
    else {
      try { o.mkdir(path.dirname(settingsPath), { recursive: true }); } catch {  }
      o.writeFile(settingsPath, `${JSON.stringify(settings, null, 2)}\n`);
      done.push("updated the one-door agent hook in .claude/settings.json (commit it)");
    }
  }
  for (const line of done) o.out(`rightkit-gate: ${line}`);
  o.out("rightkit-gate: no git hook is written: commit and push run no gate and no local hook check (the gate is for building)");
  return 0;
}

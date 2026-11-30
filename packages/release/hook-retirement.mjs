import path from "node:path";

export const HOOK_MARKER = "rightkit-ownership-precommit v1";
export const FOREIGN_PRE_COMMIT = "pre-commit.rightkit-foreign";

const GATE_HEADER = /^# Mandatory local (?:check and )?gate before every push \(rightkit-gate install-hook\)\. Never bypass with --no-verify\.$/;
const FORWARDER_HEADER = /^# rightkit-gate install-hook: core\.hooksPath=\.githooks hides \.git\/hooks, so run this repository's own (\S+) hook from there\.$/;

const lines = (text) => String(text).replace(/\r\n/g, "\n").split("\n");

export function hookKind(name, text, { scripts = true } = {}) {
  const [shebang, second = "", third = ""] = lines(text);
  if (shebang !== "#!/bin/sh") return null;
  if ([second, third].some((line) => line.startsWith(`# ${HOOK_MARKER}`))) return "ownership";
  if (!scripts) return null;
  if (name === "pre-push" && GATE_HEADER.test(second)) return "gate";
  const forwarded = FORWARDER_HEADER.exec(second)?.[1];
  if (forwarded && (forwarded === name || (name === FOREIGN_PRE_COMMIT && forwarded === "pre-commit"))) return "forwarder";
  return null;
}

export function retireHooksIn(dir, ops, { scripts = true, removeEmptyDir = scripts } = {}) {
  let names;
  try { names = [...ops.readdir(dir)].map(String).sort(); } catch { return { found: false, removed: [], restored: [], remaining: [], removedDir: false }; }
  const removed = []; const restored = []; const kinds = new Map();
  for (const name of names) {
    const file = path.join(dir, name);
    let kind = null;
    try {
      const stat = ops.lstat(file);
      if (stat.isFile() && !stat.isSymbolicLink()) kind = hookKind(name, ops.readFile(file), { scripts });
    } catch { kind = null; }
    kinds.set(name, kind);
    if (!kind) continue;
    try { ops.unlink(file); removed.push(name); } catch { kinds.set(name, null); }
  }
  if (kinds.get("pre-commit") === "ownership" && removed.includes("pre-commit") && names.includes(FOREIGN_PRE_COMMIT) && kinds.get(FOREIGN_PRE_COMMIT) === null) {
    try { ops.rename(path.join(dir, FOREIGN_PRE_COMMIT), path.join(dir, "pre-commit")); restored.push("pre-commit"); } catch {  }
  }
  let left = names.filter((name) => !removed.includes(name));
  if (restored.length) left = [...left.filter((name) => name !== FOREIGN_PRE_COMMIT), "pre-commit"].sort();
  let removedDir = false;
  if (removeEmptyDir && removed.length && !left.length) { try { ops.rmdir(dir); removedDir = true; } catch {  } }
  return { found: true, removed, restored, remaining: left, removedDir };
}

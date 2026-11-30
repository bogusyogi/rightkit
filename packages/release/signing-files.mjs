import { readdirSync } from "node:fs";
import path from "node:path";

export function fsListRustFiles(root) {
  return (dir) => {
    const out = [];
    const walk = (rel) => {
      let entries;
      try { entries = readdirSync(path.resolve(root, rel), { withFileTypes: true }); }
      catch (error) { if (error?.code === "ENOENT" || error?.code === "ENOTDIR") return true; return false; }
      for (const entry of entries) {
        const child = rel === "." ? entry.name : `${rel}/${entry.name}`;
        if (entry.isDirectory()) { if (entry.name === "target" || entry.name === "node_modules" || entry.name === ".git") continue; if (!walk(child)) return false; }
        else out.push(child);
      }
      return true;
    };
    return walk(String(dir).replaceAll("\\", "/")) ? out : null;
  };
}

export function gitListRustFiles(list, commit, appDir = ".") {
  return (dir) => {
    const rel = path.posix.normalize(appDir === "." ? String(dir) : `${appDir}/${dir}`);
    const names = list(commit, rel);
    if (!Array.isArray(names)) return null;
    const prefix = appDir === "." ? "" : `${appDir}/`;
    return names.map((name) => (prefix && name.startsWith(prefix) ? name.slice(prefix.length) : name));
  };
}

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

export function resolveOnPath(cmd, { env = process.env, platform = process.platform, exists = (f) => { try { return fs.statSync(f).isFile(); } catch { return false; } } } = {}) {
  if (typeof cmd !== "string" || !cmd) return null;
  const exts = platform === "win32" ? (path.extname(cmd) ? [""] : String(env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean).map((e) => e.toLowerCase())) : [""];
  const p = platform === "win32" ? path.win32 : path.posix;
  if (p.isAbsolute(cmd)) { for (const e of exts) if (exists(cmd + e)) return cmd + e; return null; }
  if (cmd.includes("/") || cmd.includes("\\")) return null;
  const dirs = String(env.PATH ?? env.Path ?? "").split(platform === "win32" ? ";" : ":").filter(Boolean);
  for (const dir of dirs) for (const e of exts) { const f = p.join(dir, cmd + e); if (exists(f)) return f; }
  return null;
}

export function versionKey(cmd, args, file, { stat = (f) => fs.statSync(f), read = (f) => fs.readFileSync(f) } = {}) {
  if (!file || /\.(cmd|bat)$/i.test(file)) return null;
  let bytes; try { if (!stat(file)?.isFile?.()) return null; bytes = read(file); } catch { return null; }
  const content = crypto.createHash("sha256").update(bytes).digest("hex");
  return crypto.createHash("sha256").update(JSON.stringify(["rightkit.tool-version/2", cmd, args, content])).digest("hex");
}

export function rememberedVersion(cmd, args, { run, storeFile = null, env = process.env, platform = process.platform, resolve = resolveOnPath, stat, readFile = (f) => fs.readFileSync(f, "utf8"), writeFile = (f, t) => { fs.mkdirSync(path.dirname(f), { recursive: true }); const tmp = `${f}.${process.pid}.tmp`; fs.writeFileSync(tmp, t); fs.renameSync(tmp, f); } } = {}) {
  const key = storeFile ? versionKey(cmd, args, resolve(cmd, { env, platform }), stat ? { stat } : {}) : null;
  let store = {};
  if (key) { try { store = JSON.parse(readFile(storeFile)) ?? {}; } catch { store = {}; } if (typeof store[key] === "string" && store[key]) return store[key]; }
  const version = run(cmd, args);
  if (key && typeof version === "string" && version) { try { writeFile(storeFile, JSON.stringify({ ...store, [key]: version })); } catch {  } }
  return version;
}

import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const GUARD_VERDICT_SCHEMA = "rightkit.guard-verdict/1";
const PACKAGE_DIR = path.dirname(fileURLToPath(import.meta.url));

const identityMemo = new Map();
export function packageCodeIdentity(dir = PACKAGE_DIR) {
  if (identityMemo.has(dir)) return identityMemo.get(dir);
  const h = createHash("sha256");
  const walk = (d) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
      if (e.name === "node_modules" || e.name.startsWith(".")) continue;
      const p = path.join(d, e.name);
      if (e.isDirectory()) walk(p);
      else if (e.isFile()) { h.update(path.relative(dir, p).split(path.sep).join("/")); h.update("\0"); h.update(fs.readFileSync(p)); h.update("\0"); }
    }
  };
  walk(dir);
  const id = h.digest("hex"); identityMemo.set(dir, id); return id;
}

export function guardVerdict({ commonDir, tree, tier, refuse = [], code = packageCodeIdentity(), node = process.version, platform = `${process.platform}-${process.arch}` } = {}) {
  if (typeof commonDir !== "string" || !commonDir || !/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(String(tree ?? "")) || typeof tier !== "string" || typeof code !== "string") return null;
  const key = createHash("sha256").update(JSON.stringify({ schema: GUARD_VERDICT_SCHEMA, tree, tier, refuse: [...refuse].sort(), code, node, platform })).digest("hex");
  const dir = path.join(commonDir, "rightkit-gate-cache", "guard-verdicts"); const file = path.join(dir, `${key}.json`);
  return {
    key, file,
    passed: () => { try { const r = JSON.parse(fs.readFileSync(file, "utf8")); return r?.schema === GUARD_VERDICT_SCHEMA && r.status === "pass" && r.tree === tree && r.tier === tier; } catch { return false; } },
    pass: () => { try { fs.mkdirSync(dir, { recursive: true }); const tmp = `${file}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify({ schema: GUARD_VERDICT_SCHEMA, status: "pass", tree, tier, at: new Date().toISOString() })}\n`); fs.renameSync(tmp, file); } catch {  } },
  };
}

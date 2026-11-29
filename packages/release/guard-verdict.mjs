// The kept pass of the app rules a `right-release` command runs before it starts (app-check.mjs guardCommand), for a command launched by the gate inside
// its snapshot of a commit (source-split.mjs).
//
// Why it exists: every such command ran the whole rule set again, on a fresh export of the commit to a temporary folder, with nothing kept. One gate run
// starts several of them (web-build, stage-sidecar, then build, package and qa), so the same rules ran over the same commit three times and more in one run,
// each time after copying every committed file out of git (HeardRight on the Dell, 30 Nov 2026: 3,243 files; the web-build step sat 57 s before vite
// started, on a commit whose rules had passed from the gate's own cache four minutes earlier). Adrian: "no reruns, no repeat calls. no going over things
// that haven't changed."
//
// What is kept: a pass only, never a failure, under the checkout's git common directory beside the gate's own rule verdicts. The key names everything the
// verdict depends on: the commit's tree, the rule tier, the rules no baseline may excuse, the code of this package, Node and the platform. A change to any
// of them is a different key, so the rules run again.

import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const GUARD_VERDICT_SCHEMA = "rightkit.guard-verdict/1";
const PACKAGE_DIR = path.dirname(fileURLToPath(import.meta.url));

const identityMemo = new Map();
/** sha256 over every file of the package at `dir` (the rule code a verdict depends on), node_modules and dot-entries left out. */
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

/**
 * The kept verdict for one commit tree, tier and refusal list: `{ key, passed(), pass() }`, or null when anything it needs is missing (then the rules run,
 * as before). `passed()` is true only for a stored pass of this exact key; `pass()` stores one (written beside, then renamed; a cache, so a write that
 * fails is not an error).
 */
export function guardVerdict({ commonDir, tree, tier, refuse = [], code = packageCodeIdentity(), node = process.version, platform = `${process.platform}-${process.arch}` } = {}) {
  if (typeof commonDir !== "string" || !commonDir || !/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(String(tree ?? "")) || typeof tier !== "string" || typeof code !== "string") return null;
  const key = createHash("sha256").update(JSON.stringify({ schema: GUARD_VERDICT_SCHEMA, tree, tier, refuse: [...refuse].sort(), code, node, platform })).digest("hex");
  const dir = path.join(commonDir, "rightkit-gate-cache", "guard-verdicts"); const file = path.join(dir, `${key}.json`);
  return {
    key, file,
    passed: () => { try { const r = JSON.parse(fs.readFileSync(file, "utf8")); return r?.schema === GUARD_VERDICT_SCHEMA && r.status === "pass" && r.tree === tree && r.tier === tier; } catch { return false; } },
    pass: () => { try { fs.mkdirSync(dir, { recursive: true }); const tmp = `${file}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify({ schema: GUARD_VERDICT_SCHEMA, status: "pass", tree, tier, at: new Date().toISOString() })}\n`); fs.renameSync(tmp, file); } catch { /* a cache */ } },
  };
}

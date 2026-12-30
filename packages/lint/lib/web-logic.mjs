// No logic in TypeScript: screens draw and load Rust. In the roots an app declares, cryptography, network, browser storage,
// raw clipboard access and state types are refused outside the loader files it names. It is a ratchet against logic coming
// back, not a proof that none is there; the proof is the app's journeys.
//
// rightkit-lint.json: { "webLogic": { "roots": ["web/src"], "allow": { "web/src/lib/store.ts": ["localStorage"] } } }

import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";

export const RULES = {
  clipboard: /\bnavigator\s*(?:\?\.|\.)\s*clipboard\b/,
  "crypto.subtle": /\bcrypto\s*(?:\?\.|\.)\s*subtle\b/,
  fetch: /(?<![\w$.])fetch\s*\(|\b(?:window|self|globalThis)\s*(?:\?\.|\.)\s*fetch\b|\bXMLHttpRequest\b/,
  indexedDB: /\bindexedDB\b/,
  localStorage: /\b(?:local|session)Storage\b/,
  // A named set of phases, stages, steps, states or statuses written out in TypeScript (named union, enum,
  // indexed-access alias dodge, or inline string-literal union on a phase/stage/step/state/status field) is a state machine's alphabet.
  "state-machine":
    /\btype\s+\w*(?:Phase|Stage|Step|State|Status)\s*=\s*(?:\|?\s*["']|\w+(?:<[^>\n]+>)?\s*\[\s*["'])|\b(?:const\s+)?enum\s+\w*(?:Phase|Stage|Step|State|Status)\b|(?:^|[\s{;,])(?:readonly\s+)?(?:phase|stage|step|state|status)\??\s*:\s*\|?\s*["'][^"'\n]*["']\s*\|/,
};

const SOURCE = /\.(?:ts|tsx|js|jsx|mjs)$/;
const SKIPPED = /(?:\.test\.|\.d\.ts$)/;
const SKIPPED_DIRS = new Set(["node_modules", "dist", "dist-test", "pkg", "target", ".git"]);

/** The text with comments and the insides of strings blanked, line breaks kept. State types are read before this. */
export function code(text, keepStrings = false) {
  let out = "";
  const blank = (s) => s.replace(/[^\n]/g, " ");
  // Comments and the three string forms, whichever starts first. A template's `${}` is blanked with it.
  const token = /\/\/[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`/g;
  let at = 0;
  for (const found of text.matchAll(token)) {
    const [whole] = found;
    out += text.slice(at, found.index);
    out += whole.startsWith("/") ? blank(whole) : keepStrings ? whole : whole[0] + blank(whole.slice(1, -1)) + whole.at(-1);
    at = found.index + whole.length;
  }
  return out + text.slice(at);
}

function files(root, dir) {
  const full = path.join(root, dir);
  if (!existsSync(full)) return [];
  return readdirSync(full, { withFileTypes: true }).flatMap((entry) => {
    const rel = `${dir}/${entry.name}`;
    if (entry.isDirectory()) return SKIPPED_DIRS.has(entry.name) ? [] : files(root, rel);
    return SOURCE.test(entry.name) && !SKIPPED.test(entry.name) ? [rel] : [];
  });
}

/** `{ findings, unused }`: each use outside the allowlist, and each allowance nothing uses any more. */
export function checkWebLogic(root) {
  const config = path.join(root, "rightkit-lint.json");
  const value = existsSync(config) ? JSON.parse(readFileSync(config, "utf8")).webLogic : undefined;
  if (!value || !Array.isArray(value.roots) || value.roots.length === 0) {
    throw new Error(`${config}: webLogic.roots must list the folders to check`);
  }
  const allow = value.allow ?? {};
  const used = new Set();
  const findings = [];
  for (const dir of value.roots) {
    if (!existsSync(path.join(root, dir))) throw new Error(`${config}: webLogic root ${dir} does not exist`);
    for (const file of files(root, dir.replace(/\/+$/, ""))) {
      const text = readFileSync(path.join(root, file), "utf8");
      const stripped = code(text);
      const bare = stripped.split("\n");
      for (const [rule, pattern] of Object.entries(RULES)) {
        const hits = [];
        if (rule === "state-machine") {
          for (const found of stripped.matchAll(new RegExp(pattern.source, "g"))) {
            hits.push(stripped.slice(0, found.index).split("\n").length);
          }
        } else {
          bare.forEach((line, i) => { if (pattern.test(line)) hits.push(i + 1); });
        }
        if (hits.length === 0) continue;
        if ((allow[file] ?? []).includes(rule)) used.add(`${file}\0${rule}`);
        else findings.push(...hits.map((line) => ({ file, line, rule })));
      }
    }
  }
  const unused = Object.entries(allow).flatMap(([file, rules]) => rules.filter((rule) => !used.has(`${file}\0${rule}`)).map((rule) => ({ file, rule })));
  return { findings, unused };
}

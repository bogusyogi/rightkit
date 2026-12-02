import fs from "node:fs";
import path from "node:path";
import { OWNER_SESSION_NAMES } from "./control-service.mjs";
import { detectJourneyCrates } from "./enforcement.mjs";

const REGISTRY = JSON.parse(fs.readFileSync(new URL("./release-switch-registry.json", import.meta.url), "utf8"));

const SKIPPED_TREE = /(^|\/)(?:node_modules|vendor|target|dist|\.git|\.pnpm-store)\//;
const SOURCE_EXT = /\.(?:rs|ts|tsx|js|jsx|mjs|cjs|py|ps1|sh|toml|json|ya?ml|swift|kt|kts)$/i;
const CONFIG_FILE = /(^|\/)(?:rightkit-qa|journeys)\.toml$/;
const MAX_BYTES = 1024 * 1024;

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const DENIED = [...REGISTRY.denyNames.filter((entry) => ["S1", "S2", "S3", "S4"].includes(entry.class)).map((entry) => entry.name), ...OWNER_SESSION_NAMES];
const DENIED_NAMES = new RegExp(`(?<![A-Za-z0-9_-])(?:${DENIED.map(escapeRegExp).join("|")})(?![A-Za-z0-9_-])`);

export const NO_FAKE_DATA_RULES = Object.freeze([
  { id: "seed", re: /\bseed_\w+|\bseed\s*\(|\bStateSeed\b|\bstate_seeds?\b|^\s*\[+\s*(?:\w+\.)?seeds?\s*\]+/m, what: "seeded data" },
  { id: "fixture", re: /\b(?:ipc_)?fixtures?\b|\bFixture[A-Z]\w*/, what: "a fixture standing in for real data" },
  { id: "mock", re: /\bmock_\w+|\bMock[A-Z]\w*|\bmocks?\b/, what: "a mock" },
  { id: "fake", re: /\bfake_\w+|\bFake[A-Z]\w*|\bStub[A-Z]\w*|\bdummy[_ ]?data\b/, what: "fake or dummy data" },
  { id: "data-root-override", re: DENIED_NAMES, what: "a selector, data-root, suite-root or identity override" },
  { id: "environment-redirect", re: /\.envs?\(\s*"(?:HOME|USERPROFILE|APPDATA|LOCALAPPDATA|TMPDIR|TEMP|TMP|XDG_[A-Z_]+)"|\bset_var\(\s*"(?:HOME|USERPROFILE|APPDATA|LOCALAPPDATA|XDG_[A-Z_]+)"|\b(?:process\.)?env\.(?:HOME|USERPROFILE|APPDATA|LOCALAPPDATA|XDG_[A-Z_]+)\s*=(?!=)/, what: "a redirected home, profile or data folder" },
]);

export const NO_FAKE_DATA_CONFIG_RULES = Object.freeze([
  { id: "config-data-root", re: /^\s*(?:data_root|state_root|suite_root|data_dir|home_dir|store_root|identity_root|settings_file|state_seeds?)\s*=/m, what: "a data-root override in the QA config" },
  { id: "config-data-kind", re: /^\s*data\s*=\s*"(?!real")[^"]*"/m, what: "journey data other than real" },
]);

const lineOf = (text, index) => { let line = 1; for (let i = 0; i < index; i += 1) if (text.charCodeAt(i) === 10) line += 1; return line; };

export function noFakeDataFindings({ root, files, readFile = (rel) => fs.readFileSync(path.join(root, ...rel.split("/"))) }) {
  const list = files.map((f) => String(f).replaceAll("\\", "/")).filter((f) => !SKIPPED_TREE.test(f) && SOURCE_EXT.test(f));
  const journeyDirs = detectJourneyCrates(files.map((f) => String(f).replaceAll("\\", "/")), readFile);
  const out = [];
  for (const file of list) {
    const config = CONFIG_FILE.test(file);
    const journey = [...journeyDirs].some((dir) => file.startsWith(dir));
    if (!config && !journey) continue;
    let bytes;
    try { bytes = Buffer.from(readFile(file)); } catch { continue; }
    if (bytes.length > MAX_BYTES || bytes.includes(0)) continue;
    const text = bytes.toString("utf8");
    const rules = [...(journey ? NO_FAKE_DATA_RULES : []), ...(config ? [...NO_FAKE_DATA_RULES, ...NO_FAKE_DATA_CONFIG_RULES] : [])];
    const seen = new Set();
    for (const rule of rules) {
      if (seen.has(rule.id)) continue;
      const hit = rule.re.exec(text);
      if (!hit) continue;
      seen.add(rule.id);
      const line = lineOf(text, hit.index);
      out.push({
        file,
        subject: `${file}#${rule.id}`,
        problem: `${file}:${line} uses ${rule.what} (\`${hit[0].trim().slice(0, 60)}\`): journeys and the QA config run on the owner's real data under the snapshot and restore, with no seed, fixture, mock or redirect (ADR-0005, GATE-CONTRACT GC-A09)`,
        fix: "delete it: a journey does what a person does in the installed app, and the snapshot and restore protect the real data",
      });
    }
  }
  return out;
}

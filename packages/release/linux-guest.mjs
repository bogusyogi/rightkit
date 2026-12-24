#!/usr/bin/env node
// The guest installer and uninstaller of a Linux archive, written from templates/linux-guest with the
// app's names and sentences. A linux build step runs it before the archive is packed:
//   node node_modules/@rightkit/release/linux-guest.mjs --values <guest.json> --out <dir>
import * as nodeFs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const GUEST_SCRIPTS = Object.freeze(["install.sh", "uninstall.sh"]);

// A file, command or folder name the scripts use unquoted.
const NAME = /^[a-z0-9][a-z0-9-]*$/;
// Text the scripts print: no character a shell or a printf format reads.
const WORDS = /^[^"'`$\\%@\r\n]+$/;

const VALUES = Object.freeze({
  mark: /^# [A-Za-z0-9_.-]+$/,
  unit: /^[A-Za-z0-9_-]+\.service$/,
  cli: NAME,
  tool: NAME,
  engine: NAME,
  context: NAME,
  dataDir: NAME,
  stateDir: /^[A-Za-z0-9_-][A-Za-z0-9 _.-]*(\/[A-Za-z0-9_-][A-Za-z0-9 _.-]*)*$/,
  tmpPrefix: NAME,
  passPrefix: NAME,
  product: WORDS,
  owner: WORDS,
  approveNote: WORDS,
  revokeNote: WORDS,
});

// @DATA_DIR@ in a template is the value `dataDir`.
const keyOf = (token) => token.toLowerCase().replace(/_([a-z])/g, (_, c) => c.toUpperCase());

export function checkGuestValues(values) {
  if (!values || typeof values !== "object" || Array.isArray(values)) throw new Error("linux guest: the values must be an object");
  const unknown = Object.keys(values).filter((key) => !Object.hasOwn(VALUES, key));
  if (unknown.length) throw new Error(`linux guest: unknown value(s): ${unknown.join(", ")}`);
  for (const [key, shape] of Object.entries(VALUES)) {
    if (typeof values[key] !== "string" || !shape.test(values[key])) throw new Error(`linux guest: value ${key} is missing or holds a character the scripts cannot carry`);
  }
  return values;
}

export function renderGuestScript(template, values) {
  return template.replaceAll("\r\n", "\n").replace(/@([A-Z_]+)@/g, (_, token) => {
    const key = keyOf(token);
    if (!Object.hasOwn(VALUES, key)) throw new Error(`linux guest: the template asks for an unknown value @${token}@`);
    return values[key];
  });
}

export function writeGuestScripts({ values, out, fs = nodeFs }) {
  checkGuestValues(values);
  const templates = path.join(path.dirname(fileURLToPath(import.meta.url)), "templates", "linux-guest");
  fs.mkdirSync(out, { recursive: true });
  return GUEST_SCRIPTS.map((name) => {
    const file = path.join(out, name);
    fs.writeFileSync(file, renderGuestScript(fs.readFileSync(path.join(templates, name), "utf8"), values));
    fs.chmodSync(file, 0o755);
    return file;
  });
}

function main(argv) {
  const flags = new Map();
  for (let i = 0; i < argv.length; i += 2) {
    if (!["--values", "--out"].includes(argv[i]) || argv[i + 1] === undefined) throw new Error("usage: linux-guest.mjs --values <file.json> --out <dir>");
    flags.set(argv[i], argv[i + 1]);
  }
  if (flags.size !== 2) throw new Error("usage: linux-guest.mjs --values <file.json> --out <dir>");
  const values = JSON.parse(nodeFs.readFileSync(flags.get("--values"), "utf8"));
  for (const file of writeGuestScripts({ values, out: flags.get("--out") })) console.log(`linux guest: wrote ${file}`);
}

const realOrSelf = (file) => {
  try { return nodeFs.realpathSync(file); } catch { return path.resolve(file); }
};

if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}

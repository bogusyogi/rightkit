/**
 * A native program's string table, written into its source from an Xcode string catalog and the
 * program's own JSON of extra strings:
 *
 *   { "fromMac": [key], "overrides": { key: { language: text } }, "strings": { key: { language: text } } }
 *
 * `fromMac` keys are taken from the catalog, `overrides` replace single translations of those, and
 * `strings` are keys the catalog does not have. A missing translation is the empty string. Only the
 * rows of the table are written; they are laid out as rustfmt lays them out.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const END = "\n];\n";
const MAX_WIDTH = 100;
const ARRAY_WIDTH = 60;
const SHORT_ELEMENT = 10;

function width(text) {
  let total = 0;
  for (const ch of text) {
    const c = ch.codePointAt(0);
    const wide =
      (c >= 0x1100 && c <= 0x115f) ||
      (c >= 0x2e80 && c <= 0xa4cf) ||
      (c >= 0xac00 && c <= 0xd7a3) ||
      (c >= 0xf900 && c <= 0xfaff) ||
      (c >= 0xfe30 && c <= 0xfe6f) ||
      (c >= 0xff00 && c <= 0xff60) ||
      (c >= 0xffe0 && c <= 0xffe6) ||
      (c >= 0x20000 && c <= 0x3fffd);
    total += wide ? 2 : 1;
  }
  return total;
}

function literal(text) {
  return `"${text.replaceAll("\\", "\\\\").replaceAll('"', '\\"').replaceAll("\n", "\\n")}"`;
}

function array(values) {
  const items = values.map(literal);
  const widths = items.map(width);
  const sizes = items.map((item) => Buffer.byteLength(item));
  const flat = `[${items.join(", ")}]`;
  if (width(flat) <= ARRAY_WIDTH) return [`        ${flat},`];
  const lines = [];
  if (Math.max(...sizes) > SHORT_ELEMENT) {
    lines.push("        [");
    for (const item of items) lines.push(`            ${item},`);
    lines.push("        ],");
    return lines;
  }
  lines.push("        [");
  let line = "            ";
  let lineWidth = 12;
  let empty = true;
  items.forEach((item, i) => {
    const add = widths[i] + 1;
    if (!empty && lineWidth + 1 + add > MAX_WIDTH) {
      lines.push(line);
      line = "            ";
      lineWidth = 12;
      empty = true;
    }
    if (!empty) {
      line += " ";
      lineWidth += 1;
    }
    line += `${item},`;
    lineWidth += add;
    empty = false;
  });
  lines.push(line);
  lines.push("        ],");
  return lines;
}

/** The table's rows as `[key, translations]`, in the byte order of the keys. */
export function catalogEntries({ mac, own, languages, macName = "the catalog", ownName = "the strings file" }) {
  const rows = new Map();
  for (const key of own.fromMac) {
    const found = mac[key];
    if (!found) throw new Error(`${ownName}: fromMac key is not in ${macName}: ${key}`);
    const values = languages.map((language) => found.localizations?.[language]?.stringUnit?.value ?? "");
    const over = own.overrides[key] ?? {};
    for (const language of Object.keys(over)) {
      if (!languages.includes(language)) throw new Error(`${ownName}: unknown language ${language} for ${key}`);
    }
    rows.set(key, languages.map((language, i) => over[language] ?? values[i]));
  }
  for (const [key, translations] of Object.entries(own.strings)) {
    if (rows.has(key)) throw new Error(`${ownName}: ${key} is also taken from the Mac catalog`);
    rows.set(key, languages.map((language) => translations[language] ?? ""));
  }
  for (const key of Object.keys(own.overrides)) {
    if (!own.fromMac.includes(key)) throw new Error(`${ownName}: override for a key not taken from the Mac catalog: ${key}`);
  }
  return [...rows.entries()].sort((a, b) => Buffer.compare(Buffer.from(a[0]), Buffer.from(b[0])));
}

function rows(entries) {
  const out = [];
  for (const [key, values] of entries) {
    out.push("    (");
    out.push(`        ${literal(key)},`);
    out.push(...array(values));
    out.push("    ),");
  }
  return out.join("\n");
}

/**
 * Writes the rows of `const <table>` in `config.target`, or with `check` only compares them. The table
 * holds `config.languages.length` translations per key, in that order. Every path in `config` is
 * relative to `config.root`. Returns the process exit code.
 */
export function generateNativeCatalog(config, { check = false, log = console.log, error = console.error } = {}) {
  const { root, mac, own, target, table, languages, command, label } = config;
  const path = (p) => join(root, p);
  const json = (p) => JSON.parse(readFileSync(path(p), "utf8"));
  const current = readFileSync(path(target), "utf8");
  const eol = current.includes("\r\n") ? "\r\n" : "\n";
  const text = current.replaceAll("\r\n", "\n");
  const start = `const ${table}: &[(&str, [&str; ${languages.length}])] = &[\n`;
  const from = text.indexOf(start);
  if (from < 0) throw new Error(`${target}: cannot find ${table}`);
  const bodyStart = from + start.length;
  const bodyEnd = text.indexOf(END, bodyStart);
  if (bodyEnd < 0) throw new Error(`${target}: cannot find the end of ${table}`);
  const entries = catalogEntries({ mac: json(mac).strings, own: json(own), languages, macName: mac, ownName: own });
  const wanted = text.slice(0, bodyStart) + rows(entries) + text.slice(bodyEnd);

  if (wanted === text) {
    log(`${label}: ${table} ${check ? "current" : "unchanged"}`);
    return 0;
  }
  if (check) {
    const a = text.split("\n");
    const b = wanted.split("\n");
    let line = 0;
    while (line < a.length && line < b.length && a[line] === b[line]) line += 1;
    error(`${target} line ${line + 1} differs from the generator output`);
    error(`  file:      ${a[line] ?? "(end of file)"}`);
    error(`  generated: ${b[line] ?? "(end of file)"}`);
    error(`run ${command}`);
    return 1;
  }
  writeFileSync(path(target), eol === "\r\n" ? wanted.replaceAll("\n", "\r\n") : wanted);
  log(`${label}: wrote ${table}`);
  return 0;
}

import { readFileSync, writeFileSync, existsSync, readdirSync } from "node:fs";
import { join } from "node:path";

const TYPES = new Set(["bool", "int", "double", "string", "choice", "list", "map"]);
const PUBLISHERS = new Set(["mac", "windows", "both", "none"]);
const FIELDS = new Set([
  "key", "type", "mac", "win", "mac_computed", "win_computed", "mac_store", "choices", "min", "max",
  "section", "label", "note", "owner_only", "published_by", "new", "win_switch",
]);

function parseValue(text, at) {
  if (text === "true") return true;
  if (text === "false") return false;
  if (/^-?\d+$/.test(text)) return Number(text);
  if (/^-?\d+\.\d+$/.test(text)) return { decimal: Number(text) };
  if (text.startsWith('"')) return parseString(text, at);
  if (text.startsWith("[")) {
    const items = [];
    let rest = text.slice(1).trim();
    while (!rest.startsWith("]")) {
      if (!rest.startsWith('"')) throw new Error(`${at}: expected a string in the list`);
      const end = stringEnd(rest);
      items.push(parseString(rest.slice(0, end), at));
      rest = rest.slice(end).trim();
      if (rest.startsWith(",")) rest = rest.slice(1).trim();
      else if (!rest.startsWith("]")) throw new Error(`${at}: expected , or ] in the list`);
    }
    if (rest.slice(1).trim() !== "") throw new Error(`${at}: text after the list`);
    return items;
  }
  throw new Error(`${at}: cannot read the value ${text}`);
}

function stringEnd(text) {
  for (let i = 1; i < text.length; i += 1) {
    if (text[i] === "\\") i += 1;
    else if (text[i] === '"') return i + 1;
  }
  throw new Error("unterminated string");
}

function parseString(text, at) {
  const end = stringEnd(text);
  if (text.slice(end).trim() !== "") throw new Error(`${at}: text after the string`);
  return text.slice(1, end - 1).replace(/\\(["\\])/g, "$1");
}

export function parseManifest(text, name = "manifest") {
  const items = [];
  let current = null;
  text.split("\n").forEach((raw, index) => {
    const line = raw.trim();
    const at = `${name}:${index + 1}`;
    if (line === "" || line.startsWith("#")) return;
    if (line === "[[setting]]") {
      current = {};
      items.push(current);
      return;
    }
    const m = line.match(/^(\w+) = (.*)$/);
    if (!m || !current) throw new Error(`${at}: cannot read the line`);
    if (!FIELDS.has(m[1])) throw new Error(`${at}: unknown field ${m[1]}`);
    if (m[1] in current) throw new Error(`${at}: ${m[1]} is set twice`);
    current[m[1]] = parseValue(m[2], at);
  });
  for (const item of items) {
    for (const field of Object.keys(item)) {
      const v = item[field];
      if (v && typeof v === "object" && "decimal" in v) item[field] = v.decimal;
    }
  }
  return items;
}

export function validate(items, sections, name = "manifest") {
  const seen = new Set();
  for (const s of items) {
    const where = `${name}: ${s.key ?? "(no key)"}`;
    if (typeof s.key !== "string" || !/^\w+$/.test(s.key)) throw new Error(`${where}: bad key`);
    if (seen.has(s.key)) throw new Error(`${where}: listed twice`);
    seen.add(s.key);
    if (!TYPES.has(s.type)) throw new Error(`${where}: bad type`);
    if (!sections.includes(s.section)) throw new Error(`${where}: bad section`);
    if (!PUBLISHERS.has(s.published_by)) throw new Error(`${where}: bad published_by`);
    if (typeof s.label !== "string" || s.label === "") throw new Error(`${where}: no label`);
    if (typeof s.owner_only !== "boolean") throw new Error(`${where}: owner_only must be true or false`);
    for (const platform of ["mac", "win"]) {
      const v = s[platform];
      if (v === undefined) continue;
      const ok = {
        bool: typeof v === "boolean",
        int: Number.isInteger(v),
        double: typeof v === "number",
        string: typeof v === "string",
        choice: typeof v === "string" && (platform !== "mac" || !s.choices || s.choices.includes(v)),
        list: Array.isArray(v),
        map: Array.isArray(v),
      }[s.type];
      if (!ok) throw new Error(`${where}: ${platform} default does not fit type ${s.type}`);
    }
    if (s.win_switch !== undefined && (s.win_switch !== true || s.type !== "bool" || typeof s.win !== "boolean")) {
      throw new Error(`${where}: win_switch is for a switch with a Windows default`);
    }
    const onMac = s.mac !== undefined || s.mac_computed !== undefined;
    const onWin = s.win !== undefined || s.win_computed !== undefined;
    const expected = !onMac && !onWin ? "none" : onMac && onWin ? "both" : onMac ? "mac" : "windows";
    if (s.published_by === "none" ? false : s.published_by !== expected) {
      throw new Error(`${where}: published_by is ${s.published_by} but the defaults say ${expected}`);
    }
  }
}

const SMALL = (s) => s.mac !== undefined && s.mac_computed === undefined;

function num(v, type) {
  if (type === "double" && Number.isInteger(v)) return `${v}.0`;
  return String(v);
}

function quote(text) {
  return `"${text.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
}

function upperSnake(key) {
  return key.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toUpperCase();
}

function swiftFile(items) {
  const keys = items.filter((s) => (s.mac !== undefined || s.mac_computed !== undefined));
  const out = [];
  out.push("enum GeneratedSettings {");
  out.push("    enum Key {");
  for (const s of keys) out.push(`        static let ${s.key} = ${quote(s.mac_store ?? s.key)}`);
  out.push("    }");
  out.push("");
  out.push("    static let userSettable: Set<String> = [");
  for (const s of items.filter((i) => !i.owner_only)) out.push(`        ${quote(s.key)},`);
  out.push("    ]");
  out.push("");
  out.push("    enum Default {");
  for (const s of items.filter(SMALL)) {
    if (s.type === "map") continue;
    let line;
    if (s.type === "bool") line = `static let ${s.key}: Bool = ${s.mac}`;
    else if (s.type === "int") line = `static let ${s.key}: Int = ${s.mac}`;
    else if (s.type === "double") line = `static let ${s.key}: Double = ${num(s.mac, "double")}`;
    else if (s.type === "list") line = `static let ${s.key}: [String] = [${s.mac.map(quote).join(", ")}]`;
    else line = `static let ${s.key}: String = ${quote(s.mac)}`;
    out.push(`        ${line}`);
  }
  out.push("    }");
  out.push("}");
  out.push("");
  return out.join("\n");
}

/**
 * The manifest as a Swift `SettingsSpec` (RightKitSettingsModel), for a screen that draws settings: each key's
 * default (the Mac one, else the Windows one), declared choices and number range.
 */
export function hubSwiftFile(items, { enumName }, { command, manifest }) {
  const tables = { flags: [], numbers: [], strings: [], windowsStrings: [], lists: [], choices: [], ranges: [] };
  const list = (v) => `[${v.map(quote).join(", ")}]`;
  for (const s of items) {
    const v = s.mac ?? s.win;
    const row = (table, value) => tables[table].push(`        ${quote(s.key)}: ${value},`);
    if (s.choices !== undefined) row("choices", list(s.choices));
    if (s.min !== undefined && s.max !== undefined) row("ranges", `${s.min}...${s.max}`);
    if (v === undefined || s.type === "map") continue;
    if (s.type === "bool") row("flags", String(v));
    else if (s.type === "int" || s.type === "double") row("numbers", String(v));
    else if (s.type === "list") row("lists", list(v));
    else {
      row("strings", quote(v));
      if (s.win !== undefined && s.win !== v) row("windowsStrings", quote(s.win));
    }
  }
  const types = {
    flags: "Bool", numbers: "Double", strings: "String", windowsStrings: "String",
    lists: "[String]", choices: "[String]", ranges: "ClosedRange<Double>",
  };
  const out = [];
  out.push(`// Generated by \`${command}\` from \`${manifest}\`; do not edit.`);
  out.push("import RightKitSettingsModel");
  out.push("");
  out.push(`enum ${enumName} {`);
  for (const [name, rows] of Object.entries(tables)) {
    if (rows.length === 0) out.push(`    static let ${name}: [String: ${types[name]}] = [:]`);
    else out.push(`    static let ${name}: [String: ${types[name]}] = [`, ...rows, "    ]");
    out.push("");
  }
  out.push("    static let spec = SettingsSpec(");
  out.push("        flags: flags, numbers: numbers, strings: strings, windowsStrings: windowsStrings,");
  out.push("        lists: lists, choices: choices, ranges: ranges)");
  out.push("}");
  out.push("");
  return out.join("\n");
}

function nameListFile(read, { source, constName, enumName }) {
  const text = read(source);
  const found = text.match(new RegExp(`${constName}: \\[&str; (\\d+)\\] = \\[([\\s\\S]*?)\\];`));
  if (!found) throw new Error(`${source}: cannot find ${constName}`);
  const names = [...found[2].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  if (names.length !== Number(found[1])) throw new Error(`${source}: ${constName} does not match its declared length`);
  const out = [];
  out.push(`enum ${enumName} {`);
  out.push("    static let names: Set<String> = [");
  for (const name of names) out.push(`        ${quote(name)},`);
  out.push("    ]");
  out.push("}");
  out.push("");
  return out.join("\n");
}

function defaultsRead(read, path, sourceDir, generated) {
  const names = new Set();
  const walk = (dir) => {
    for (const entry of readdirSync(path(dir), { withFileTypes: true })) {
      const rel = `${dir}/${entry.name}`;
      if (entry.isDirectory()) walk(rel);
      else if (entry.name.endsWith(".rs") && rel !== generated) {
        for (const m of read(rel).matchAll(/\bDEFAULT_[A-Z0-9_]+\b/g)) names.add(m[0]);
      }
    }
  };
  walk(sourceDir);
  return names;
}

function rustFile(items, readByWindows) {
  const win = items.filter((s) => s.win !== undefined && readByWindows.has(`DEFAULT_${upperSnake(s.key)}`));
  const switches = items.filter((s) => s.win_switch === true);
  const out = [];
  out.push(`pub const SWITCHES: [(&str, bool); ${switches.length}] = [`);
  for (const s of switches) out.push(`    (${quote(s.key)}, ${s.win}),`);
  out.push("];");
  out.push("");
  const settable = items.filter((i) => !i.owner_only);
  out.push(`pub const USER_SETTABLE: [&str; ${settable.length}] = [`);
  for (const s of settable) out.push(`    ${quote(s.key)},`);
  out.push("];");
  out.push("");
  for (const s of win) {
    if (s.type === "int") out.push(`pub const DEFAULT_${upperSnake(s.key)}: i64 = ${s.win};`);
    else if (s.type === "double") out.push(`pub const DEFAULT_${upperSnake(s.key)}: f64 = ${num(s.win, "double")};`);
    else if (s.type === "string" || s.type === "choice") {
      out.push(`pub const DEFAULT_${upperSnake(s.key)}: &str = ${quote(s.win)};`);
    }
  }
  out.push("");
  return out.join("\n");
}

function tsValue(v, type) {
  if (Array.isArray(v)) return `[${v.map(quote).join(",")}]`;
  if (typeof v === "string") return quote(v);
  return type === "double" ? String(v) : String(v);
}

function tsFile(items, sections) {
  const out = [];
  out.push('export type SettingType = "bool" | "int" | "double" | "string" | "choice" | "list" | "map";');
  out.push("export type SettingValue = boolean | number | string | string[];");
  out.push("");
  out.push("export interface SettingSpec {");
  out.push("  key: string;");
  out.push("  type: SettingType;");
  out.push("  mac?: SettingValue;");
  out.push("  win?: SettingValue;");
  out.push("  macComputed?: string;");
  out.push("  winComputed?: string;");
  out.push("  choices?: string[];");
  out.push("  min?: number;");
  out.push("  max?: number;");
  out.push(`  section: ${sections.map(quote).join(" | ")};`);
  out.push("  label: string;");
  out.push("  note?: string;");
  out.push("  ownerOnly: boolean;");
  out.push('  publishedBy: "mac" | "windows" | "both" | "none";');
  out.push("}");
  out.push("");
  out.push("export const SETTINGS: readonly SettingSpec[] = [");
  for (const s of items) {
    const f = [`key:${quote(s.key)}`, `type:${quote(s.type)}`];
    if (s.mac !== undefined) f.push(`mac:${tsValue(s.mac, s.type)}`);
    if (s.win !== undefined) f.push(`win:${tsValue(s.win, s.type)}`);
    if (s.mac_computed !== undefined) f.push(`macComputed:${quote(s.mac_computed)}`);
    if (s.win_computed !== undefined) f.push(`winComputed:${quote(s.win_computed)}`);
    if (s.choices !== undefined) f.push(`choices:${tsValue(s.choices, "list")}`);
    if (s.min !== undefined) f.push(`min:${s.min}`);
    if (s.max !== undefined) f.push(`max:${s.max}`);
    f.push(`section:${quote(s.section)}`, `label:${quote(s.label)}`);
    if (s.note !== undefined) f.push(`note:${quote(s.note)}`);
    f.push(`ownerOnly:${s.owner_only}`, `publishedBy:${quote(s.published_by)}`);
    out.push(`  { ${f.join(", ")} },`);
  }
  out.push("];");
  out.push("");
  out.push("const BY_KEY: ReadonlyMap<string, SettingSpec> = new Map(SETTINGS.map((s) => [s.key, s]));");
  out.push("");
  out.push("export function settingSpec(key: string): SettingSpec | undefined {");
  out.push("  return BY_KEY.get(key);");
  out.push("}");
  out.push("");
  return out.join("\n");
}

const BEGIN = "<!-- settings-manifest:begin -->";
const END = "<!-- settings-manifest:end -->";

function cell(v) {
  return String(v).replaceAll("|", "\\|").replaceAll("\n", " ");
}

function shown(s, platform) {
  const value = platform === "mac" ? s.mac : s.win;
  const computed = platform === "mac" ? s.mac_computed : s.win_computed;
  if (value !== undefined) {
    if (Array.isArray(value)) return value.length === 0 ? "empty" : `\`${value.join(", ")}\``;
    if (typeof value === "boolean") return value ? "on" : "off";
    if (value === "") return "empty";
    return `\`${s.type === "double" ? num(value, "double") : value}\``;
  }
  if (computed !== undefined) return `computed: ${computed}`;
  return "none";
}

function docsBlock(items, { intro, sectionColumn = "Section" }) {
  const out = [];
  out.push(BEGIN);
  out.push("");
  out.push("## Manifest table (generated)");
  out.push("");
  out.push(intro);
  out.push("");
  out.push(`| Key | Type | Mac default | Windows default | ${sectionColumn} | Label | Owner-only | Published by | Note |`);
  out.push("|---|---|---|---|---|---|---|---|---|");
  for (const s of items) {
    out.push(
      `| \`${s.key}\` | ${s.type} | ${cell(shown(s, "mac"))} | ${cell(shown(s, "win"))} | ${s.section} | ${cell(s.label)} | ${s.owner_only ? "yes" : "no"} | ${s.published_by} | ${cell(s.note ?? "")} |`,
    );
  }
  out.push("");
  out.push(END);
  return out.join("\n");
}

function docsFile(items, read, docs) {
  const text = read(docs.path);
  const block = docsBlock(items, docs);
  const a = text.indexOf(BEGIN);
  const b = text.indexOf(END);
  if (a >= 0 && b > a) return text.slice(0, a) + block + text.slice(b + END.length);
  const at = docs.anchor ? text.indexOf(docs.anchor) : -1;
  if (at < 0) throw new Error(`${docs.path}: neither the generated markers nor "${docs.anchor ?? "(no anchor)"}" found`);
  return `${text.slice(0, at)}${block}\n\n${text.slice(at)}`;
}

/** The owner-only settings of the remote tools, generated from rightkit-remote-gateway. */
function remoteGatewayKeys() {
  return JSON.parse(readFileSync(new URL("./remote-protected-keys.json", import.meta.url), "utf8"));
}

function ownerLists(read, { source, keys: keysName, prefixes: prefixesName }) {
  const text = read(source);
  const list = (name) => {
    const at = text.indexOf(`pub const ${name}`);
    const start = text.indexOf("= &[", at);
    const end = text.indexOf("];", start);
    if (at < 0 || start < 0 || end < 0) throw new Error(`${source}: cannot find ${name}`);
    return [...text.slice(start, end).matchAll(/"(\w+)"/g)].map((m) => m[1]);
  };
  return { source, keys: list(keysName), prefixes: list(prefixesName) };
}

function ownerCheck(items, read, ownerKeys) {
  const { source, keys, prefixes } =
    ownerKeys === "remote-gateway"
      ? { source: "the RightKit remote tools list", ...remoteGatewayKeys() }
      : ownerLists(read, ownerKeys);
  const isProtected = (key) => keys.includes(key) || prefixes.some((p) => key.startsWith(p));
  const problems = [];
  for (const s of items) {
    if (isProtected(s.key) !== s.owner_only) {
      problems.push(`${s.key}: owner_only is ${s.owner_only} but the protected lists say ${isProtected(s.key)}`);
    }
  }
  for (const key of keys) {
    if (!items.some((s) => s.key === key)) problems.push(`${key}: protected in ${source}, missing from the manifest`);
  }
  return problems;
}

/**
 * Generates an application's settings files from its manifest. Every path in `config` is relative
 * to `config.root`. Returns the process exit code.
 */
export function generateSettings(config, { check = false, log = console.log, error = console.error } = {}) {
  const path = (p) => join(config.root, p);
  const read = (p) => readFileSync(path(p), "utf8").replaceAll("\r\n", "\n");
  const items = parseManifest(read(config.manifest), config.manifest);
  validate(items, config.sections, config.manifest);
  const problems = ownerCheck(items, read, config.ownerKeys);

  const outputs = [
    [config.swift, swiftFile(items)],
    [config.nameList.swift, nameListFile(read, config.nameList)],
    [config.rust.path, rustFile(items, defaultsRead(read, path, config.rust.sources, config.rust.path))],
    [config.typescript, tsFile(items, config.sections)],
    [config.docs.path, docsFile(items, read, config.docs)],
  ];
  if (config.hubSwift) outputs.push([config.hubSwift.path, hubSwiftFile(items, config.hubSwift, config)]);

  let stale = 0;
  for (const [file, content] of outputs) {
    const current = existsSync(path(file)) ? read(file) : null;
    if (current === content) continue;
    stale += 1;
    if (check) error(`${file} is out of date; run ${config.command}`);
    else writeFileSync(path(file), content);
  }
  for (const problem of problems) error(`owner-only: ${problem}`);

  if (check) {
    if (stale > 0 || problems.length > 0) return 1;
    log(`settings manifest: ${items.length} settings; generated files current`);
    return 0;
  }
  log(`settings manifest: ${items.length} settings; wrote ${stale} file(s)`);
  return problems.length > 0 ? 1 : 0;
}

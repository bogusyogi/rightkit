#!/usr/bin/env node
// Writes settings-manifest/remote-protected-keys.json from the list in rightkit-remote-gateway-tools,
// which is the source of truth. `--check` fails when the file differs.
import { readFileSync, writeFileSync } from "node:fs";

const source = new URL("../../../crates/rightkit-remote-gateway-tools/src/settings.rs", import.meta.url);
const target = new URL("../settings-manifest/remote-protected-keys.json", import.meta.url);

const read = (url) => readFileSync(url, "utf8").replaceAll("\r\n", "\n");
const text = read(source);
const names = new Map([...text.matchAll(/pub const (KEY_\w+): &str\s*=\s*"([^"]*)"/g)].map((m) => [m[1], m[2]]));

function list(name) {
  const marker = `pub const ${name}: &[&str] = &[`;
  const at = text.indexOf(marker);
  const end = text.indexOf("];", at);
  if (at < 0 || end < 0) throw new Error(`cannot find ${name}`);
  return [...text.slice(at + marker.length, end).matchAll(/\b(KEY_\w+)\b|"([^"]*)"/g)].map((m) => {
    if (!m[1]) return m[2];
    const key = names.get(m[1]);
    if (key === undefined) throw new Error(`${name}: ${m[1]} has no literal value`);
    return key;
  });
}

const out = `${JSON.stringify({ keys: list("PROTECTED_KEYS"), prefixes: list("PROTECTED_PREFIXES") }, null, 2)}\n`;

if (process.argv.includes("--check")) {
  if (read(target) !== out) {
    console.error("remote-protected-keys.json differs from rightkit-remote-gateway; run scripts/protected-keys.mjs");
    process.exit(1);
  }
} else {
  writeFileSync(target, out);
}

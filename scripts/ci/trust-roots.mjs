// The suite's public keys have one owner, contracts/right-suite-api.v1.json. A copied key would keep trusting an old one after a change.
import path from "node:path";
import { readBytes } from "./run-files.mjs";

const suiteKeys = (root) => JSON.parse(readBytes(root, "contracts/right-suite-api.v1.json").toString("utf8"));

const literal = (text) => text.replace(/[\\^$.*+?()[\]{}|/]/g, "\\$&");
const SKIPPED_TREE = /^docs\/|(^|\/)(node_modules|target|\.git)\//;
const TEST_SEGMENT = /(^|\/)(tests?|__tests__|test-vectors|fixtures)(\/|$)/i;
const TEST_NAME = /\.(?:test|spec)\.|_tests?\./;
const scanned = (file) => !SKIPPED_TREE.test(file) && !TEST_SEGMENT.test(file) && !TEST_NAME.test(path.posix.basename(file)) && !/\.md$/i.test(file);
const TAURI_CONF = /(^|\/)tauri[^/]*\.conf\.json$/;
const OWNER_GENERATOR = "scripts/gen-suite-api.mjs";
const OWNER_FILES = new Set([
  "contracts/right-suite-api.v1.json",
  "crates/rightkit-license/src/suite_api_generated.rs",
  "crates/rightkit-license/test-vectors/right-suite-api.v1.json",
  "packages/app-update/src/suite-api.generated.ts",
  "swift/RightKitSwift/Sources/RightKitLicense/RightSuiteAPI.generated.swift",
]);
function textOf(root, file) {
  const bytes = readBytes(root, file);
  return bytes === null || bytes.includes(0) ? null : bytes.toString("utf8");
}
function matchLines(text, pattern) {
  const lines = [];
  let line = 1;
  let at = 0;
  for (const m of text.matchAll(pattern)) {
    for (; at < m.index; at += 1) if (text.charCodeAt(at) === 10) line += 1;
    if (lines.at(-1) !== line) lines.push(line);
  }
  return lines;
}
const listed = (lines) => `${lines.slice(0, 8).join(",")}${lines.length > 8 ? ",…" : ""}`;
const lineAt = (text, offset) => (offset < 0 ? 1 : text.slice(0, offset).split("\n").length);
const INT_SUFFIX = "(?:_?u8)?";
const FILL = "(?:\\s|//[^\\n]*|/\\*[\\s\\S]*?\\*/)*";
const SEPARATOR = `${FILL},${FILL}`;
export function licenceKeyPatterns(hex) {
  if (!/^[0-9a-f]{64}$/i.test(hex)) throw new Error(`the suite licence public key is not 64 hex digits: ${JSON.stringify(hex)}`);
  const key = Buffer.from(hex, "hex");
  const bytes = [...key];
  const array = (element) => bytes.map(element).join(SEPARATOR);
  const decimal = array((b) => `${b}${INT_SUFFIX}`);
  const prefixed = array((b) => `0x${b < 16 ? "0?" : ""}${b.toString(16)}${INT_SUFFIX}`);
  const url = key.toString("base64url");
  const standard = key.toString("base64").replace(/=+$/, "");
  const same = url === standard;
  return [
    { subject: "licence-key:bytes", what: "as a byte array", pattern: new RegExp(`(?<![\\w.])(?:${decimal}|${prefixed})(?![\\w.])`, "gi") },
    { subject: "licence-key:escaped", what: "as \\x escapes", pattern: new RegExp(bytes.map((b) => `\\\\x${b < 16 ? "0" : ""}${b.toString(16)}`).join(""), "gi") },
    { subject: "licence-key:hex", what: "as 64 hex digits", pattern: new RegExp(hex, "gi") },
    { subject: "licence-key:base64url", what: "as unpadded base64url", pattern: new RegExp(`${literal(url)}${same ? "(?!=)" : ""}`, "g") },
    { subject: "licence-key:base64", what: "as base64", pattern: new RegExp(`${literal(standard)}${same ? "=" : "=?"}`, "g") },
  ];
}
export function updaterKeyPattern(keys) {
  const texts = keys.map((k) => k.publicKey);
  if (texts.some((t) => typeof t !== "string" || t === "")) throw new Error("a suite updater public key has no text");
  return texts.length ? new RegExp(texts.map(literal).join("|"), "g") : null;
}
const KEY_SOURCES = "rightkit_license::suite_api::LICENSE_PUBLIC_KEY (Rust), the suite-api export of @rightkit/app-update (TypeScript) or RightSuiteAPI (Swift)";
export function suiteKeyLiteral(root, files) {
  const suite = suiteKeys(root);
  const updater = updaterKeyPattern(suite.updaterPublicKeys);
  const forms = [
    ...licenceKeyPatterns(suite.licensePublicKeyHex).map((form) => ({ ...form, what: `carries the suite licence public key ${form.what}`, fix: `take the key from ${KEY_SOURCES}; never paste a copy` })),
    ...(updater ? [{ subject: "updater-key", what: "carries the suite updater public key text", pattern: updater, skipsTauriConf: true, fix: `plugins.updater.pubkey of a tauri.conf.json is the one committed copy (Tauri's plugin config requires it); anywhere else take the key from ${KEY_SOURCES}` }] : []),
  ];
  const owner = files.includes(OWNER_GENERATOR);
  const out = [];
  for (const file of files) {
    if (!scanned(file) || (owner && OWNER_FILES.has(file))) continue;
    const text = textOf(root, file);
    if (text === null) continue;
    for (const form of forms) {
      if (form.skipsTauriConf && TAURI_CONF.test(file)) continue;
      const lines = matchLines(text, form.pattern);
      if (lines.length) out.push({ file, subject: form.subject, problem: `${file}:${listed(lines)} ${form.what}`, fix: form.fix });
    }
  }
  return out;
}
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
function declaredPlaceholders(root, files) {
  const ledgers = new Map();
  for (const file of files) {
    if (path.posix.basename(file) !== "placeholders.json" || !scanned(file)) continue;
    const text = textOf(root, file);
    let list;
    try { list = JSON.parse(text ?? "").replace; } catch { continue; }
    if (!Array.isArray(list)) continue;
    ledgers.set(path.posix.dirname(file), list.filter((e) => isObject(e) && typeof e.file === "string" && typeof e.marker === "string" && e.marker !== ""));
  }
  return (file, text) => {
    for (let dir = path.posix.dirname(file); ; dir = path.posix.dirname(dir)) {
      const list = ledgers.get(dir);
      if (list) {
        const relative = path.posix.relative(dir, file);
        return list.some((entry) => entry.file === relative && text.includes(entry.marker));
      }
      if (dir === "." || dir === "/") return false;
    }
  };
}
export function suiteUpdaterKey(root, files) {
  const declared = declaredPlaceholders(root, files);
  const accepted = new Set(suiteKeys(root).updaterPublicKeys.map((k) => k.publicKey));
  const fix = "set plugins.updater.pubkey to a copy of a publicKey in contracts/right-suite-api.v1.json updaterPublicKeys; the conf holds a copy only because Tauri's plugin config requires one, and the app takes the key from the contract everywhere else";
  const out = [];
  for (const file of files) {
    if (!TAURI_CONF.test(file) || !scanned(file)) continue;
    const text = textOf(root, file);
    if (text === null) continue;
    let conf;
    try { conf = JSON.parse(text.replace(/^﻿/, "")); } catch { out.push({ file, subject: "unparseable", problem: `${file} is not valid JSON, so its plugins.updater.pubkey cannot be checked`, fix }); continue; }
    const updater = conf?.plugins?.updater;
    if (!isObject(updater)) continue;
    const block = text.search(/"updater"\s*:/);
    const { pubkey } = updater;
    if (typeof pubkey === "string" && declared(file, pubkey)) continue;
    let why;
    let offset = block;
    if (pubkey === undefined) { if (!/(^|\/)tauri\.conf\.json$/.test(file)) continue; why = "has no plugins.updater.pubkey"; }
    else {
      offset = text.indexOf('"pubkey"', Math.max(block, 0));
      if (typeof pubkey !== "string") why = "has a plugins.updater.pubkey that is not a string";
      else if (!accepted.has(pubkey)) why = `has plugins.updater.pubkey "${pubkey.slice(0, 32)}${pubkey.length > 32 ? "…" : ""}", which is not a publicKey of the suite contract`;
    }
    if (why) out.push({ file, subject: "plugins.updater.pubkey", problem: `${file}:${lineAt(text, offset)} ${why}`, fix });
  }
  return out;
}
const RECORD_STORE_READER = "from_record_store";
const RECORD_STORE_CALL = new RegExp(literal(`${RECORD_STORE_READER}(`), "g");
const RECORD_STORE_OWNER = "crates/rightkit-license/";
export function engineRecordStore(root, files) {
  const out = [];
  for (const file of files) {
    if (path.posix.extname(file) !== ".rs" || !scanned(file) || file.startsWith(RECORD_STORE_OWNER)) continue;
    const text = textOf(root, file);
    if (text === null || !text.includes(`${RECORD_STORE_READER}(`)) continue;
    out.push({ file, subject: RECORD_STORE_READER, problem: `${file}:${listed(matchLines(text, RECORD_STORE_CALL))} calls ${RECORD_STORE_READER}: the engine reads the owner's record store itself`, fix: 'have the owner binary hand the engine a snapshot through rightkit_credentials::handoff instead (rightkit-credentials README "Helpers, sidecars and CLIs")' });
  }
  return out;
}

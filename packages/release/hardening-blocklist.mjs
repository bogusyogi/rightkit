import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { resolveManagedRoots } from "./managed-roots.mjs";

// The leak scan's private patterns (Adrian's ruling K7, orthic#35): local paths, prompt markers and internal model names.
// They are not in this public package. Each release machine keeps them in `<build control root>/hardening-blocklist.json`
// (beside the build broker's config.json), or a release names the file with `--blocklist`. The scan is mandatory: with no
// readable, valid file, hardeningscan refuses to pass.
export const HARDENING_BLOCKLIST_FILE = "hardening-blocklist.json";
export const HARDENING_BLOCKLIST_KIND = "rightkit-hardening-blocklist";
const ID = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

export function defaultHardeningBlocklistPath(options = {}) {
  return path.join(resolveManagedRoots(options).controlRoot, HARDENING_BLOCKLIST_FILE);
}

function compile(entry, where, kind) {
  if (!entry || typeof entry !== "object" || Array.isArray(entry)) throw new Error(`${where}: each ${kind} rule must be an object`);
  const { id, pattern, flags = "", message } = entry;
  if (typeof id !== "string" || !ID.test(id)) throw new Error(`${where}: ${kind} rule id must be a lowercase slug`);
  if (typeof pattern !== "string" || !pattern) throw new Error(`${where}: ${kind} rule ${id} needs a pattern`);
  if (typeof flags !== "string" || /[^imsu]/.test(flags)) throw new Error(`${where}: ${kind} rule ${id} flags may only be i, m, s, u`);
  if (typeof message !== "string" || message.trim().length < 6) throw new Error(`${where}: ${kind} rule ${id} needs a message`);
  let regex;
  try { regex = new RegExp(pattern, `g${flags}`); } catch (error) { throw new Error(`${where}: ${kind} rule ${id} pattern is not a regular expression: ${error.message}`); }
  if (regex.test("")) throw new Error(`${where}: ${kind} rule ${id} pattern matches the empty string`);
  regex.lastIndex = 0;
  const allowExact = entry.allowExact;
  if (allowExact !== undefined && (typeof allowExact !== "string" || !allowExact)) throw new Error(`${where}: ${kind} rule ${id} allowExact must be a string`);
  return Object.freeze({ id, regex, message: message.trim(), ...(allowExact ? { allowExact } : {}) });
}

// Parse and check a blocklist document. Throws with a reason; never returns an empty list.
export function parseHardeningBlocklist(text, where = HARDENING_BLOCKLIST_FILE) {
  let doc;
  try { doc = JSON.parse(String(text).replace(/^﻿/, "")); } catch (error) { throw new Error(`${where} is not valid JSON: ${error.message}`); }
  if (doc?.schemaVersion !== 1 || doc?.kind !== HARDENING_BLOCKLIST_KIND) throw new Error(`${where} must have schemaVersion 1 and kind ${HARDENING_BLOCKLIST_KIND}`);
  if (!Array.isArray(doc.content) || doc.content.length === 0) throw new Error(`${where} must list at least one content rule`);
  if (doc.paths !== undefined && !Array.isArray(doc.paths)) throw new Error(`${where} paths must be a list`);
  const content = doc.content.map((entry) => compile(entry, where, "content"));
  const paths = (doc.paths ?? []).map((entry) => compile(entry, where, "path"));
  const ids = [...content, ...paths].map((rule) => rule.id);
  const dup = ids.find((id, index) => ids.indexOf(id) !== index);
  if (dup) throw new Error(`${where}: rule id ${dup} is listed twice`);
  return Object.freeze({ content: Object.freeze(content), paths: Object.freeze(paths) });
}

// Load the machine's blocklist (or the named file). A missing file is refused with where to put it.
export function loadHardeningBlocklist(file = defaultHardeningBlocklistPath()) {
  if (!existsSync(file)) {
    throw new Error(`the leak scan's private blocklist is missing: put it at ${file} (or pass --blocklist <file>). `
      + "The scan is mandatory and does not run without it (orthic#35).");
  }
  return parseHardeningBlocklist(readFileSync(file, "utf8"), file);
}

// The exact tokens an allowance may name, by rule id (rules that declare allowExact).
export function hardeningAllowanceRules(blocklist) {
  return Object.freeze(Object.fromEntries(blocklist.content.filter((rule) => rule.allowExact).map((rule) => [rule.id, Object.freeze({ exact: rule.allowExact })])));
}

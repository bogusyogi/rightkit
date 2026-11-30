import fs from "node:fs";
import path from "node:path";

const IMPORT = /(?:\bfrom\s*|\bimport\s*\(?\s*)["'](\.{1,2}\/[^"']+\.(?:mjs|cjs|js))["']/g;

export function codeClosure(entries, base, { readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  const seen = new Map();
  const todo = [...entries];
  while (todo.length) {
    const file = todo.pop();
    if (seen.has(file)) continue;
    const text = readFile(file);
    seen.set(file, text);
    const code = text.replace(/^[ \t]*\/\/.*$/gm, "");
    for (const m of code.matchAll(IMPORT)) todo.push(path.resolve(path.dirname(file), m[1]));
  }
  return [...seen].map(([file, text]) => ({ name: path.relative(base, file).split(path.sep).join("/"), text })).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

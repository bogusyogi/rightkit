// The value exports of an installed ES module, read from its text so that screens which need a browser are covered too.
// `open` is true when a module re-exports everything from another package.
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

export function moduleExports(file, seen = new Set()) {
  const names = new Set();
  let open = false;
  if (seen.has(file)) return { values: [], open };
  seen.add(file);
  const text = readFileSync(file, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
  for (const match of text.matchAll(/^export\s+(?:async\s+)?(?:function\*?|const|let|var|class)\s+([A-Za-z_$][\w$]*)/gm)) names.add(match[1]);
  if (/^export\s+default\b/m.test(text)) names.add('default');
  for (const match of text.matchAll(/^export\s*\{([^}]*)\}/gm)) {
    for (const part of match[1].split(',')) if (part.trim()) names.add(part.trim().split(/\s+as\s+/).pop().trim());
  }
  for (const match of text.matchAll(/^export\s*\*\s*from\s*["']([^"']+)["']/gm)) {
    const target = path.resolve(path.dirname(file), match[1]);
    if (!match[1].startsWith('.')) { open = true; continue; }
    if (!existsSync(target)) throw new Error(`${file} re-exports a missing file ${match[1]}`);
    const nested = moduleExports(target, seen);
    open ||= nested.open;
    for (const name of nested.values) if (name !== 'default') names.add(name);
  }
  return { values: [...names].sort(), open };
}

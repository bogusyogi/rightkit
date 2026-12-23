import fs from "node:fs";
import path from "node:path";

export function readDaemonSource(entry, seen = new Set()) {
  const resolved = path.resolve(entry);
  if (seen.has(resolved)) return "";
  seen.add(resolved);
  const text = fs.readFileSync(resolved, "utf8");
  const dir = path.dirname(resolved);
  const parts = [text];
  for (const match of text.matchAll(/export\s+\*\s+from\s+"(\.[^"]+)"/g)) {
    const base = path.join(dir, match[1]);
    const file = [`${base}.ts`, `${base}.tsx`, path.join(base, "index.ts")].find((candidate) =>
      fs.existsSync(candidate),
    );
    if (file) parts.push(readDaemonSource(file, seen));
  }
  // A host module may re-export the package's types; read their declarations from the installed package.
  for (const match of text.matchAll(/export\s+\*\s+from\s+"@rightkit\/agent-ui-core\/(lib\/types\/[^"]+)"/g)) {
    const file = path.resolve("node_modules/@rightkit/agent-ui-core/dist", `${match[1]}.d.ts`);
    parts.push(readDaemonSource(file, seen));
  }
  return parts.join("\n");
}

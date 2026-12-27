// A .gate.toml that writes the same table twice. A TOML parser refuses such a file as a whole, and a reader that takes the text
// apart (namedFolders in scripts/preflight.mjs) silently uses the first one: either way the second table's steps never run.
// Two merges that each add the same [workspace.<name>] produce exactly this without a conflict when they land in different places.
export function repeatedGateTables(text) {
  const seen = new Map(); const out = [];
  let inString = null;
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (inString) { if (line.includes(inString)) inString = null; continue; }
    const open = /("""|''')/.exec(line);
    if (open && line.indexOf(open[1], open.index + 3) === -1) { inString = open[1]; continue; }
    const m = /^\s*\[\s*([A-Za-z0-9_-]+(?:\s*\.\s*(?:[A-Za-z0-9_-]+|"[^"]*"))*)\s*\]\s*(?:#.*)?$/.exec(line);
    if (!m) continue;
    const name = m[1].replace(/\s+/g, "").replace(/"/g, "");
    if (seen.has(name)) out.push(`.gate.toml:${i + 1}: [${name}] is written a second time (first at line ${seen.get(name)}); the steps of one of the two never run`);
    else seen.set(name, i + 1);
  }
  return out;
}

/** The features Gate builds and tests a crate with (`features` under its [workspace.<crate>]), or [] when it names none. */
export function gateFeatures(text, crate) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((line) => line.trim() === `[workspace.${crate}]`);
  if (start < 0) return [];
  const rest = lines.slice(start + 1);
  const end = rest.findIndex((line) => /^\s*\[/.test(line));
  const line = (end < 0 ? rest : rest.slice(0, end)).find((entry) => /^\s*features\s*=/.test(entry));
  if (line === undefined) return [];
  const value = /^\s*features\s*=\s*"([^"]*)"\s*(?:#.*)?$/.exec(line);
  if (!value) throw new Error(`.gate.toml [workspace.${crate}] features must be one line of comma-separated names in double quotes`);
  return value[1].split(",").map((name) => name.trim()).filter(Boolean);
}

const OWN_LOCK_RECORD = /^\?\? (?:[^\0]*\/)?\.right-release\/locks\/[^\0/]+$/;

// Not source: Legion's own state, untracked, and the AGENTS.md that the workspace's rules generate in place.
const AGENT_RECORD = /^(?:\?\? (?:[^\0]*\/)?\.legion\/|(?:\?\?| M|M |MM) (?:[^\0]*\/)?AGENTS\.md$)/;
export function stripOwnLockRecords(status) {
  const records = status.split("\0");
  const kept = [];
  for (let index = 0; index < records.length; index += 1) {
    const record = records[index];
    if (!record) continue;
    if (OWN_LOCK_RECORD.test(record) || AGENT_RECORD.test(record)) continue;
    kept.push(record);
    if (/^[RC]/.test(record) || /^.[RC]/.test(record)) kept.push(records[++index] ?? "");
  }
  return kept.length ? `${kept.join("\0")}\0` : "";
}

function porcelainPath(entry) {
  const m = /^([ MADRCU?!]{2} |[MADRCU?!] )/.exec(entry);
  return m ? entry.slice(m[0].length) : entry;
}

export function assertCleanSource({ status, commandId = "release" }) {
  if (typeof status !== "string") throw new Error("release source status is required");
  status = stripOwnLockRecords(status);
  if (status.length !== 0) {
    const files = status.split("\0").filter(Boolean).map(porcelainPath).slice(0, 10);
    throw new Error(`${commandId} requires a clean working tree; commit or stash first:\n${files.map((file) => `- ${file}`).join("\n")}`);
  }
}

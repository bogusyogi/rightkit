// How an app declares which shared packages do not apply to it, and which of those declarations are ruled valid.
// The port matrix (scripts/generate-port-matrix.mjs) reads them.
import { existsSync, readFileSync, statSync } from "node:fs";
import path from "node:path";

function requiresDesktopAgentSurface(app, profile, data) {
  return profile === "desktop" && (data?.defaultApps ?? []).includes(app);
}

const entrypointFile = (entry) => entry.split(/#|::/)[0];
const looksLikePath = (text) => /[\\/]/.test(text) || /\.[A-Za-z0-9]+$/.test(text);
export function validateApplicabilityRecord(id, raw, { spec, root }) {
  const result = { row: id, status: "unrecorded", role: null, entrypoints: [], unverifiedEntrypoints: 0, problems: [] };
  if (raw === undefined) return result;
  const bad = (reason) => result.problems.push(`${id}: ${reason}`);
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) { bad("applicability record must be an object { role, entrypoints }"); result.status = "invalid"; return result; }
  const extra = Object.keys(raw).filter((key) => key !== "role" && key !== "entrypoints");
  if (extra.length) bad(`unknown applicability record key(s): ${extra.join(", ")}`);
  const roles = spec?.roles ?? [];
  if (!roles.includes(raw.role)) bad(`role must be one of ${roles.join("|")}, got ${JSON.stringify(raw.role)}`);
  else result.role = raw.role;
  if (!Array.isArray(raw.entrypoints)) bad("entrypoints must be an array");
  else {
    const seen = new Set();
    for (const entry of raw.entrypoints) {
      if (typeof entry !== "string" || !entry.trim()) { bad("every entrypoint must be a non-empty string"); continue; }
      const text = entry.trim();
      if (seen.has(text)) { bad(`entrypoint ${JSON.stringify(text)} is listed twice`); continue; }
      seen.add(text);
      result.entrypoints.push(text);
      const file = entrypointFile(text);
      if (!file) { bad(`entrypoint ${JSON.stringify(text)} names no file or symbol`); continue; }
      if (!looksLikePath(file)) { result.unverifiedEntrypoints += 1; continue; }
      const normalized = file.replace(/\\/g, "/");
      if (path.isAbsolute(file) || /^[A-Za-z]:/.test(file) || normalized.split("/").includes("..")) { bad(`entrypoint ${JSON.stringify(text)} must be a relative path inside the app`); continue; }
      let isFile = false;
      try { isFile = statSync(path.join(root, normalized)).isFile(); } catch {  }
      if (!isFile) bad(`entrypoint ${JSON.stringify(text)}: file not found under the app root`);
    }
    if (result.role === "absent" && raw.entrypoints.length) bad("role absent must list no entrypoints");
    if (result.role && result.role !== "absent" && !raw.entrypoints.length) bad(`role ${result.role} needs at least one real entrypoint`);
  }
  result.status = result.problems.length ? "invalid" : "recorded";
  return result;
}
const REAL_DATE = /^\d{4}-\d{2}-\d{2}$/;
function isRealDate(text) {
  if (typeof text !== "string" || !REAL_DATE.test(text)) return false;
  const date = new Date(`${text}T00:00:00Z`);
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === text;
}
const todayOf = (now) => (now instanceof Date ? now : new Date()).toISOString().slice(0, 10);
export function notApplicableEntry(id, value) {
  const reason = typeof value === "string" ? value : value && typeof value === "object" && !Array.isArray(value) ? value.reason : undefined;
  if (typeof reason !== "string" || reason.trim().length < 10) return { problem: `${id}: N/A declaration needs a reason (>= 10 chars); ignored` };
  if (typeof value === "string") return { reason: reason.trim(), issue: null, expires: null };
  const extra = Object.keys(value).filter((key) => key !== "reason" && key !== "issue" && key !== "expires");
  if (extra.length) return { problem: `${id}: N/A declaration has unknown key(s) ${extra.join(", ")}; ignored` };
  if (value.issue !== undefined && (typeof value.issue !== "string" || !value.issue.trim())) return { problem: `${id}: N/A declaration issue must be a non-empty string; ignored` };
  if (value.expires !== undefined && !isRealDate(value.expires)) return { problem: `${id}: N/A declaration expires must be a real YYYY-MM-DD date; ignored` };
  return { reason: reason.trim(), issue: value.issue?.trim() ?? null, expires: value.expires ?? null };
}
export function loadAppDeclaration(root, data) {
  const file = path.join(root, data.appDeclarationFile);
  if (!existsSync(file)) return { app: null, profile: data.defaultProfile, notApplicable: {}, notApplicableDetail: {}, records: {}, problems: [] };
  const problems = [];
  let doc = {};
  try { doc = JSON.parse(readFileSync(file, "utf8")); } catch (error) { problems.push(`${data.appDeclarationFile} unparseable: ${error.message}`); }
  const notApplicable = {};
  const notApplicableDetail = {};
  for (const [id, value] of Object.entries(doc.notApplicable ?? {})) {
    const entry = notApplicableEntry(id, value);
    if (entry.problem) { problems.push(entry.problem); continue; }
    notApplicable[id] = entry.reason;
    notApplicableDetail[id] = { issue: entry.issue, expires: entry.expires };
  }
  const records = {};
  for (const id of Object.keys(data.applicabilityRecords ?? {})) if (doc && typeof doc === "object" && Object.hasOwn(doc, id)) records[id] = doc[id];
  const app = typeof doc?.app === "string" && doc.app.trim() ? doc.app.trim() : null;
  return { app, profile: doc.profile ?? data.defaultProfile, notApplicable, notApplicableDetail, records, problems };
}
export function ratifyNotApplicable(declaration, { data, now } = {}) {
  const today = todayOf(now);
  const amendment = declaration.app && data?.appAmendments ? data.appAmendments[declaration.app] : undefined;
  const proposed = amendment?.status === "proposed";
  const live = amendment && !proposed && amendment.profile === declaration.profile && amendment.notApplicable && typeof amendment.notApplicable === "object" ? amendment.notApplicable : {};
  const ratified = {}, unratified = {};
  for (const [id, reason] of Object.entries(declaration.notApplicable)) {
    const expires = declaration.notApplicableDetail?.[id]?.expires ?? null;
    const ruling = live[id];
    const why = id === "M22" && requiresDesktopAgentSurface(declaration.app, declaration.profile, data)
      ? "RightKit #994 requires a headless release CLI for every active desktop app"
      : !declaration.app ? `${data.appDeclarationFile} names no "app"`
      : !amendment ? `appAmendments has no entry for "${declaration.app}"`
      : proposed ? `appAmendments.${declaration.app} is a proposal (status "proposed"), not a ratified ruling`
      : typeof ruling !== "string" || ruling.trim() !== reason.trim() ? `appAmendments.${declaration.app} (profile ${amendment.profile}) has no ruling for ${id} with this reason verbatim for profile ${declaration.profile}`
      : expires && expires < today ? `the declaration expired on ${expires} (today ${today}, UTC)`
      : null;
    if (why) unratified[id] = why; else ratified[id] = reason;
  }
  return { ratified, unratified };
}

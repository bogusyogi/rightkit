// The release tool only gets smaller. It packages, signs and uploads an app; from July to December 2026 it grew from 3,183 to 97,196 lines,
// one reasonable-looking check at a time, and 434 of its 545 recorded breakages were outside packaging, upload and the QA-code check
// (docs/audits/2026-12-27-past-breakages.md). ci/release-size.json holds what it may be. Both numbers only go down and the command list
// only loses names, compared with where the branch left main, so raising the limit in the same change is refused too.
export const SIZE_FILE = "ci/release-size.json";
const PACKAGE = "packages/release/";
const CODE = /\.(?:mjs|cjs|js|ts|py|ps1|sh|nsi|nsh|swift|rs)$/;
const NOT_SHIPPED = /\.test\.[cm]?[jt]s$|\/(?:test-support|node_modules|fixtures)\//;
// Room for a fix between two lowerings: less than the smallest feature that was ever added here.
export const SLACK_BYTES = 20_000;

export const releaseCode = (files) => files.filter((file) => file.startsWith(PACKAGE) && CODE.test(file) && !NOT_SHIPPED.test(file));

/** Bytes, not lines: a longer line is not a smaller tool. `size(file)` gives a file's bytes; `before` is the limit file at the base, or null. */
export function releaseSizeProblems({ files, size, commands, limit, before }) {
  const valid = (l) => l && Number.isInteger(l.maxBytes) && Number.isInteger(l.maxFiles) && Array.isArray(l.commands);
  if (!valid(limit)) return [{ subject: "limit", problem: `${SIZE_FILE} is missing or has no maxBytes, maxFiles and commands`, fix: `restore ${SIZE_FILE}` }];
  const out = [];
  const code = releaseCode(files);
  const bytes = code.reduce((sum, file) => sum + size(file), 0);
  const remove = "remove code the tool does not need for packaging, signing or upload, or put this in the Gate or the app";
  if (bytes > limit.maxBytes) out.push({ subject: "bytes", problem: `packages/release has ${bytes} bytes of code; the limit is ${limit.maxBytes}`, fix: remove });
  if (code.length > limit.maxFiles) out.push({ subject: "files", problem: `packages/release has ${code.length} code files; the limit is ${limit.maxFiles}`, fix: remove });
  if (limit.maxBytes - bytes > SLACK_BYTES) out.push({ subject: "lower-bytes", problem: `packages/release shrank to ${bytes} bytes; the limit is still ${limit.maxBytes}`, fix: `set maxBytes in ${SIZE_FILE} to ${bytes}, so the space is not used again` });
  const allowed = new Set(limit.commands);
  for (const name of commands) if (!allowed.has(name)) out.push({ subject: `command:${name}`, problem: `right-release has a new command, ${name}`, fix: remove });
  for (const name of allowed) if (!commands.includes(name)) out.push({ subject: `gone:${name}`, problem: `${SIZE_FILE} still lists ${name}, which right-release no longer has`, fix: "remove the name from the list" });
  if (valid(before)) {
    for (const key of ["maxBytes", "maxFiles"]) if (limit[key] > before[key]) out.push({ subject: `raised:${key}`, problem: `${SIZE_FILE} raises ${key} from ${before[key]} to ${limit[key]}; it only goes down`, fix: remove });
    for (const name of limit.commands) if (!before.commands.includes(name)) out.push({ subject: `added:${name}`, problem: `${SIZE_FILE} adds the command ${name}; the list only loses names`, fix: remove });
  }
  return out;
}

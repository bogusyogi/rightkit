// The finished, signed .app: every Mach-O in it, found by its magic and not by name or folder, is signed by our team, with the hardened
// runtime and a secure timestamp, and holds the architectures the app is for. What the signing search missed fails here.
import { closeSync, openSync, readSync, readdirSync } from "node:fs";
import path from "node:path";
import { spawnSync as nodeSpawnSync } from "./background-process.mjs";

const THIN = new Set([0xfeedface, 0xfeedfacf, 0xcefaedfe, 0xcffaedfe]);

function isMachO(file) {
  const head = Buffer.alloc(8);
  const fd = openSync(file, "r");
  let read;
  try { read = readSync(fd, head, 0, 8, 0); } finally { closeSync(fd); }
  if (read < 4) return false;
  const magic = head.readUInt32BE(0);
  if (THIN.has(magic) || magic === 0xbebafeca || magic === 0xbfbafeca || magic === 0xcafebabf) return true;
  // A Java class file starts with the universal binary's magic; its next word is a version, far above any count of slices.
  return magic === 0xcafebabe && read === 8 && head.readUInt32BE(4) < 40;
}

/** Every Mach-O under `root`. Links are not followed: what they name inside the bundle is read where it lies. */
export function machoFiles(root) {
  return readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(root, entry.name);
    if (entry.isDirectory()) return machoFiles(full);
    return entry.isFile() && isMachO(full) ? [full] : [];
  });
}

export function checkSignedMacCode({ app, universal = false, helpers = [], run = nodeSpawnSync }) {
  const files = machoFiles(app);
  if (!files.length) return { checked: 0 };
  const tool = (cmd, args) => {
    const result = run(cmd, args, { encoding: "utf8" });
    return { ok: Boolean(result) && !result.error && result.status === 0, text: `${result?.stdout ?? ""}\n${result?.stderr ?? ""}${result?.error?.message ?? ""}` };
  };
  const teamOf = (text) => /^TeamIdentifier=(?!not set)(\S+)\s*$/m.exec(text)?.[1] ?? null;
  const team = teamOf(tool("codesign", ["-dvvv", app]).text);
  if (!team) throw new Error(`${path.basename(app)} carries no team identifier, so its code cannot be checked against ours`);
  const problems = [];
  for (const file of files) {
    const relative = path.relative(app, file).split(path.sep).join("/");
    const wrong = (what) => problems.push(`${relative}: ${what}`);
    const verified = tool("codesign", ["--verify", "--strict", file]);
    if (!verified.ok) { wrong(`no valid signature (${verified.text.trim().split(/\r?\n/).at(-1)})`); continue; }
    const details = tool("codesign", ["-dvvv", file]).text;
    if (teamOf(details) !== team) wrong(`signed by ${teamOf(details) ?? "no team"}, not ${team}`);
    if (!/flags=0x[0-9a-f]+\([^)]*\bruntime\b[^)]*\)/i.test(details)) wrong("no hardened runtime");
    if (!/^Timestamp=/m.test(details)) wrong("no secure timestamp");
    if (!universal) continue;
    const helper = helpers.find((candidate) => relative.startsWith(`${candidate.to}/`));
    const has = tool("lipo", ["-archs", file]).text.trim().split(/\s+/);
    const lacking = (helper?.archs ?? ["x86_64", "arm64"]).filter((arch) => !has.includes(arch));
    if (lacking.length) wrong(helper && !helper.archs
      ? `the helper has no ${lacking.join(" and no ")}; a helper that is meant for one kind of Mac says so in helperApps[].archs, and the app must not start it on the other`
      : `no ${lacking.join(" and no ")}`);
  }
  if (problems.length) throw new Error(`the signed ${path.basename(app)} holds code that is not ready to ship (${problems.length}):\n${problems.map((line) => `- ${line}`).join("\n")}`);
  return { checked: files.length };
}

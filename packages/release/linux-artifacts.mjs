import { createHash } from "node:crypto";
import nodeFs from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { readSourceSplit } from "./source-split.mjs";
import { readLinuxOwnerKeys, requireLinuxOwnerKey } from "./linux-owner-key.mjs";

export const LINUX_ARTIFACTS_SCHEMA = "rightkit.linux-artifacts/1";
export const LINUX_ARCHES = Object.freeze(["x86_64", "aarch64"]);
const NAME = /^[a-z0-9][a-z0-9._-]{0,60}$/;

export function validateLinuxArchive(archive, label = "development.targets.linux.archive") {
  if (archive === undefined) return null;
  if (!archive || typeof archive !== "object" || Array.isArray(archive)) throw new Error(`${label} must be an object { name, include }`);
  const unknown = Object.keys(archive).filter((key) => !["name", "include"].includes(key));
  if (unknown.length) throw new Error(`${label} has unknown key(s): ${unknown.join(", ")} (allowed: name, include)`);
  if (typeof archive.name !== "string" || !NAME.test(archive.name)) throw new Error(`${label}.name must be a lower-case file name stem`);
  if (!Array.isArray(archive.include) || !archive.include.length) throw new Error(`${label}.include must list the files or folders to pack`);
  for (const item of archive.include) {
    if (typeof item !== "string" || !item || path.isAbsolute(item) || item.split(/[\\/]/).includes("..")) throw new Error(`${label}.include entries must be relative paths inside the app root: ${JSON.stringify(item)}`);
  }
  return { name: archive.name, include: [...archive.include] };
}

export function linuxArch(run = spawnSync) {
  const r = run("uname", ["-m"], { encoding: "utf8" });
  const arch = String(r.stdout ?? "").trim();
  if (r.status !== 0 || !LINUX_ARCHES.includes(arch)) throw new Error(`linux artifacts: unsupported or unknown architecture ${JSON.stringify(arch)} (supported: ${LINUX_ARCHES.join(", ")})`);
  return arch;
}

const versionKey = (v) => v.split(".").map((n) => Number(n));
const newer = (a, b) => { const x = versionKey(a), y = versionKey(b); for (let i = 0; i < Math.max(x.length, y.length); i++) { if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0); } return false; };

export function glibcFloor(files, { run = spawnSync, fs = nodeFs } = {}) {
  let floor = null;
  for (const file of files) {
    const head = Buffer.alloc(4);
    const fd = fs.openSync(file, "r"); try { fs.readSync(fd, head, 0, 4, 0); } finally { fs.closeSync(fd); }
    if (!head.equals(Buffer.from([0x7f, 0x45, 0x4c, 0x46]))) continue;
    const r = run("objdump", ["-T", file], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    if (r.status !== 0) throw new Error(`linux artifacts: objdump -T ${file} failed (${r.status}); the glibc floor cannot be stated`);
    for (const m of String(r.stdout).matchAll(/GLIBC_(\d+(?:\.\d+)+)/g)) if (!floor || newer(m[1], floor)) floor = m[1];
  }
  return floor;
}

function listFiles(fs, root, rel) {
  const abs = path.join(root, rel);
  const st = fs.statSync(abs);
  if (!st.isDirectory()) return [abs];
  return fs.readdirSync(abs).flatMap((entry) => listFiles(fs, root, path.join(rel, entry)));
}

export function linuxArtifactsOutDir({ root, split, env = process.env, run = spawnSync }) {
  const found = split !== undefined ? split : readSourceSplit({ env, cwd: root, run });
  return path.join(found ? found.checkoutAppRoot : root, ".right-release", "linux");
}

export function packLinuxArtifacts({ root, archive, app, version, commit, split, env = process.env, outDir = linuxArtifactsOutDir({ root, split, env }), run = spawnSync, fs = nodeFs, log = console.log, ownerKeys = readLinuxOwnerKeys() }) {
  if (!/^\d+\.\d+\.\d+([-+][0-9A-Za-z.-]+)?$/.test(String(version ?? ""))) throw new Error(`linux artifacts: version ${JSON.stringify(version)} is not semver`);
  if (!/^[0-9a-f]{40}$/.test(String(commit ?? ""))) throw new Error("linux artifacts: commit must be the 40-hex source commit");
  const arch = linuxArch(run);
  for (const item of archive.include) if (!fs.existsSync(path.join(root, item))) throw new Error(`linux artifacts: ${item} does not exist; build it before packing`);
  const shipped = archive.include.flatMap((item) => listFiles(fs, root, item));
  requireLinuxOwnerKey(shipped.map((file) => ({ name: path.relative(root, file).split(path.sep).join("/"), bytes: fs.readFileSync(file) })), ownerKeys);
  const glibc = glibcFloor(shipped, { run, fs });
  fs.mkdirSync(outDir, { recursive: true });
  const file = `${archive.name}-${version}-linux-${arch}.tar.gz`;
  const target = path.join(outDir, file);
  fs.rmSync(target, { force: true });
  const names = archive.include.map((item) => path.basename(item));
  const dup = names.find((n, i) => names.indexOf(n) !== i);
  if (dup) throw new Error(`linux artifacts: two include entries share the base name ${dup}; the archive is flat`);
  const tar = run("tar", ["-czf", file, ...archive.include.flatMap((item) => ["-C", path.resolve(root, path.dirname(item)).replaceAll("\\", "/"), path.basename(item)])], { cwd: outDir, stdio: "inherit" });
  if (tar.status !== 0) throw new Error(`linux artifacts: tar failed (${tar.status})`);
  const bytes = fs.readFileSync(target);
  const entry = { file, sha256: createHash("sha256").update(bytes).digest("hex"), size: bytes.length, glibc };
  const manifestPath = path.join(outDir, "linux-artifacts.json");
  let manifest = null;
  try { manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8")); } catch { manifest = null; }
  if (!manifest || manifest.schema !== LINUX_ARTIFACTS_SCHEMA || manifest.app !== app || manifest.version !== version || manifest.commit !== commit) {
    manifest = { schema: LINUX_ARTIFACTS_SCHEMA, app, version, commit, artifacts: {} };
  }
  manifest.artifacts[arch] = entry;
  fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  log(`right-release: linux artifact ${file} sha256 ${entry.sha256} size ${entry.size} glibc ${glibc ?? "none"}; manifest ${manifestPath}`);
  return { manifestPath, arch, ...entry };
}

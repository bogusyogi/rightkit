import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { assertNoPrivateDevEntry } from "./qa-control-scan.mjs";

const SEVEN_ZIP_CANDIDATES = [
  "C:\\Program Files\\7-Zip\\7z.exe",
  "C:\\Program Files (x86)\\7-Zip\\7z.exe",
  "/opt/homebrew/bin/7z",
  "/usr/local/bin/7z",
  "/usr/bin/7z",
];

export function resolveSevenZip({ env = process.env, exists = existsSync, which = commandPath } = {}) {
  const explicit = env.RIGHT_RELEASE_SEVENZIP;
  if (explicit) {
    if (!exists(explicit)) throw new Error(`RIGHT_RELEASE_SEVENZIP does not exist: ${explicit}`);
    return explicit;
  }
  for (const candidate of SEVEN_ZIP_CANDIDATES) {
    if (exists(candidate)) return candidate;
  }
  for (const name of ["7z", "7za", "7zz"]) {
    const found = which(name);
    if (found) return found;
  }
  throw new Error(
    "7-Zip is required to verify the NSIS installer payload but was not found; install 7-Zip (https://www.7-zip.org) or set RIGHT_RELEASE_SEVENZIP to its 7z executable",
  );
}

export function parseSevenZipListing(stdout) {
  const lines = String(stdout).replace(/\r\n?/g, "\n").split("\n");
  const start = lines.findIndex((line) => line.trim() === "----------");
  if (start === -1) return [];
  const entries = [];
  let current = null;
  for (const line of lines.slice(start + 1)) {
    const match = line.match(/^([A-Za-z][A-Za-z0-9 ]*?)\s=\s?(.*)$/);
    if (!match) continue;
    const [, key, value] = match;
    if (key === "Path") {
      if (current) entries.push(current);
      current = { name: value.replace(/\\/g, "/"), sizeBytes: null, folder: false };
    } else if (!current) continue;
    else if (key === "Size") current.sizeBytes = value.trim() === "" ? null : Number(value.trim());
    else if (key === "Folder") current.folder = value.trim() === "+";
    else if (key === "Attributes") current.folder = current.folder || value.includes("D");
  }
  if (current) entries.push(current);
  return entries.filter((entry) => !entry.folder).map(({ name, sizeBytes }) => ({ name, sizeBytes }));
}

export function listNsisPayload(installer, { sevenZip = resolveSevenZip(), run = runSevenZip } = {}) {
  const result = run(sevenZip, ["l", "-tnsis", "-slt", "--", path.resolve(installer)]);
  if (result.status !== 0) {
    throw new Error(`could not read the NSIS payload of ${installer}: ${(result.stderr || result.stdout || "").trim()}`);
  }
  return parseSevenZipListing(result.stdout);
}

// Where templates/nsis-in-place-upgrade.nsi unpacks before it swaps the install folder; 7-Zip names its members so.
const STAGED_ROOT = "$instdir.new/";

/** `exactMember`: the entry itself at the installer's root or in the staged install root, never one found by its name elsewhere. */
export function extractNsisEntry(installer, entryName, { sevenZip = resolveSevenZip(), run = runSevenZip, tempRoot = os.tmpdir(), exactMember = false } = {}) {
  const resolvedInstaller = path.resolve(installer);
  const base = path.posix.basename(String(entryName).replace(/\\/g, "/"));
  if (!base || base === "." || base === "..") throw new Error(`invalid NSIS payload entry name: ${entryName}`);
  const destination = path.join(tempRoot, `right-nsis-${process.pid}-${Math.random().toString(16).slice(2)}`);
  mkdirSync(destination, { recursive: true });
  try {
    const requested = String(entryName).replace(/\\/g, "/");
    const members = listNsisPayload(resolvedInstaller, { sevenZip, run });
    const wanted = requested.toLowerCase();
    const exact = members.filter((member) => {
      const name = member.name.toLowerCase();
      return name === wanted || (exactMember && name === STAGED_ROOT + wanted);
    });
    const matches = exactMember || exact.length > 0
      ? exact
      : members.filter((member) => path.posix.basename(member.name).toLowerCase() === base.toLowerCase());
    if (matches.length === 0) {
      throw new Error(`could not extract ${base} from ${resolvedInstaller}: no such payload entry`);
    }
    if (matches.length !== 1) {
      throw new Error(`could not uniquely identify ${base} in ${resolvedInstaller}: found ${matches.length} payload entries`);
    }
    const result = run(sevenZip, ["e", "-tnsis", "-y", `-o${destination}`, "--", resolvedInstaller, matches[0].name]);
    const extracted = path.join(destination, path.posix.basename(matches[0].name));
    if (result.status !== 0 || !existsSync(extracted)) {
      throw new Error(
        `could not extract ${base} from ${resolvedInstaller}: ${(result.stderr || result.stdout || "no such entry").trim()}`,
      );
    }
    return { name: base, bytes: readFileSync(extracted) };
  } finally {
    rmSync(destination, { recursive: true, force: true });
  }
}

export function verifyNsisEmbeddedBinary({
  installer,
  entryName,
  expectedSha256,
  sevenZip = resolveSevenZip(),
  run = runSevenZip,
  tempRoot = os.tmpdir(),
  exactMember = false,
}) {
  if (!/^[0-9a-f]{64}$/i.test(String(expectedSha256 ?? ""))) {
    throw new Error(`expected a sha256 digest for the signed ${entryName}, received ${JSON.stringify(expectedSha256)}`);
  }
  const { name, bytes } = extractNsisEntry(installer, entryName, { sevenZip, run, tempRoot, exactMember });
  const embeddedSha256 = createHash("sha256").update(bytes).digest("hex");
  if (embeddedSha256.toLowerCase() !== String(expectedSha256).toLowerCase()) {
    throw new Error(
      `the installer does not embed the signed ${name}: signed sha256 ${expectedSha256}, embedded sha256 ${embeddedSha256}. `
      + "Something rewrote the executable after it was signed, so its Authenticode signature is invalid inside the installer.",
    );
  }
  return {
    installer: path.resolve(installer),
    entry: name,
    sha256: embeddedSha256,
    sizeBytes: bytes.length,
    installerSha256: createHash("sha256").update(readFileSync(path.resolve(installer))).digest("hex"),
  };
}

/** Every file under `dir` as a "/"-separated path from it. */
function extractedFiles(dir, prefix = "") {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const name = prefix ? `${prefix}/${entry.name}` : entry.name;
    return entry.isDirectory() ? extractedFiles(path.join(dir, entry.name), name) : [name];
  });
}

/**
 * The NSIS installers a Windows target packs, as its config names them. The two NSIS contracts sign theirs (`sign.files`); an app that
 * signs its files as a portable one and packs them with its own script (Pulse) names it only among the artifacts.
 */
export function nsisInstallersOf(target) {
  if (/-before-nsis-v1$/.test(target.signingContract ?? "")) return target.sign?.files ?? [];
  return target.packageKind === "nsis" ? (target.artifacts ?? []).filter((file) => /\.exe$/i.test(file)) : [];
}

/**
 * Opens the whole finished installer and looks at every member. Refused: a member that carries the private dev entry's marker, and an
 * installer of which any member cannot be listed or extracted. Programs and DLLs with no valid signature are named and returned for the
 * evidence, not refused: apps ship other people's programs this way today, and nothing here signs a bundled resource. NSIS's own
 * plugins ($PLUGINSDIR) are not asked for a signature. The uninstaller is: `checkUninstaller(file)` throws unless this release
 * signed it, and that refuses the installer, as does a missing one where `requireUninstaller` is set. 7-Zip does not list the
 * uninstaller of every installer (none with a Welcome or Finish page), so a missing one is passed where `uninstallerSignedAtBuild` says
 * the release's signer signed one while makensis built it. `isSigned(file)` answers for one
 * extracted file and throws when it cannot check.
 */
export function inspectNsisContents(installer, { isSigned, checkUninstaller = null, requireUninstaller = false, uninstallerSignedAtBuild = false, uninstallerUnproven = "none was signed while it was built", log = console.log, sevenZip = resolveSevenZip(), run = runSevenZip, tempRoot = os.tmpdir() }) {
  const listed = listNsisPayload(installer, { sevenZip, run });
  if (!listed.length) throw new Error(`${installer} lists no member; an installer that cannot be inspected is refused`);
  const destination = mkdtempSync(path.join(tempRoot, "right-nsis-contents-"));
  try {
    // -aou keeps both of two members with one name, so neither goes unread.
    const result = run(sevenZip, ["x", "-tnsis", "-aou", "-y", `-o${destination}`, "--", path.resolve(installer)]);
    if (result.status !== 0) throw new Error(`could not extract every member of ${installer}: ${(result.stderr || result.stdout || "").trim()}`);
    const members = extractedFiles(destination).sort();
    if (members.length !== listed.length) throw new Error(`could not extract every member of ${installer}: it lists ${listed.length} and ${members.length} came out`);
    assertNoPrivateDevEntry(members.map((name) => path.join(destination, name)), `the installer ${path.basename(installer)}`);
    const unsigned = { exe: [], dll: [] };
    let uninstallers = 0;
    for (const name of members) {
      const leaf = path.posix.basename(name).toLowerCase();
      if (leaf === "uninstall.exe" && checkUninstaller) {
        uninstallers += 1;
        try { checkUninstaller(path.join(destination, name)); } catch (error) {
          throw new Error(`${path.basename(installer)}: the uninstaller it installs is not signed by this release: ${error.message}. Its installer template must hold the rk-sign-uninstaller block of @rightkit/release's templates/nsis-in-place-upgrade.nsi`);
        }
      }
      const kind = leaf.slice(-3);
      if (!/\.(?:exe|dll)$/.test(leaf) || name.startsWith("$PLUGINSDIR") || leaf === "uninstall.exe") continue;
      if (!isSigned(path.join(destination, name))) unsigned[kind].push(name);
    }
    if (requireUninstaller && !uninstallers) {
      if (!uninstallerSignedAtBuild) throw new Error(`${installer} holds no uninstall.exe that can be read and ${uninstallerUnproven}, so the uninstaller it installs cannot be proven signed. Its installer template must hold the rk-sign-uninstaller block of @rightkit/release's templates/nsis-in-place-upgrade.nsi`);
      log(`right-release: ${path.basename(installer)}: 7-Zip does not list its uninstaller; it was signed and verified while makensis built it`);
    }
    for (const [kind, what] of [["exe", "programs"], ["dll", "DLLs"]]) {
      if (unsigned[kind].length) log(`right-release: WARNING: ${path.basename(installer)} carries ${what} with no valid signature: ${unsigned[kind].join(", ")}`);
    }
    return { installer: path.resolve(installer), members: members.length, unsignedExes: unsigned.exe, unsignedDlls: unsigned.dll };
  } finally {
    rmSync(destination, { recursive: true, force: true });
  }
}

function runSevenZip(command, args) {
  return spawnSync(command, args, { encoding: "utf8", windowsHide: true, maxBuffer: 32 * 1024 * 1024 });
}

function commandPath(name) {
  const probe = process.platform === "win32" ? "where" : "which";
  const result = spawnSync(probe, [name], { encoding: "utf8", windowsHide: true });
  if (result.status !== 0) return null;
  const first = String(result.stdout).split(/\r?\n/).map((line) => line.trim()).find(Boolean);
  return first && existsSync(first) ? first : null;
}

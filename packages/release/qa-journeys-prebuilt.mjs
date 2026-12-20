// The journeys' prebuilt input, read back out of the gate's stored build. `right-release journeys-build` (a gate step) kept each
// journey's listing and executables as step outputs; this asks `gate stored <repo> --commit <sha> --to build` for the one
// workspace whose stored step kept them (a configured legacy workspace id narrows it), checks every kept file against the gate's own sha256 map and the bytes on disk, rewrites the listing's
// executable paths to the stored copies, and writes the attestation `rightkit-qa journeys run --from-cargo-json <listing>
// --prebuilt-attestation <file>` consumes (rightkit.journeys.prebuilt-input/1). Nothing is compiled here.
//
// QA must run against the build of the SAME commit it seals: the test binaries embed the paths they were compiled from
// (for example `qa-e2e/src/lib.rs` reads its gate build copy by path), so a build of another commit is refused, never reused.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

export const PREBUILT_SCHEMA = "rightkit.journeys.prebuilt-input/1";
const HEX64 = /^[0-9a-f]{64}$/;
const REQUEST_ID = /^[0-9a-f-]{8,64}$/;
const ID = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const refuse = (message) => new Error(`journeys prebuilt input refused: ${message}`);

/** Ask the gate what it stored for the build stage of `commit`. Returns the parsed JSON; a non-JSON answer is a refusal. */
export function gateStored({ gateBin, repoRoot, commit, workspace, spawn = spawnSync }) {
  const result = spawn(gateBin, ["stored", repoRoot, "--commit", commit, "--to", "build", ...(workspace ? ["--workspace", workspace] : [])], { cwd: repoRoot, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
  if (result.error) throw refuse(`the gate did not start (${result.error.message})`);
  let stored = null;
  try { stored = JSON.parse(String(result.stdout ?? "")); } catch { /* reported below */ }
  if (!stored || typeof stored !== "object") throw refuse(`\`gate stored\` printed no JSON (exit ${result.status}): ${String(result.stderr ?? "").trim().slice(0, 400) || "no message"}`);
  return stored;
}

/** The stored build step that kept `journeys/<id>/listing.json`: { folder, sums }. Throws unless exactly one step holds it. */
export function storedJourney(stored, { commit, workspace = null, id }) {
  if (!ID.test(id)) throw refuse(`journey id ${JSON.stringify(id)} is not a plain id`);
  if (stored.class_a !== "pass") throw refuse(`the gate's Class A for ${String(stored.commit ?? commit).slice(0, 12)} is ${JSON.stringify(stored.class_a ?? null)}, not pass`);
  if (String(stored.commit ?? "").toLowerCase() !== String(commit).toLowerCase()) {
    throw refuse(`the gate's stored build is for commit ${stored.commit}, not the commit being sealed (${commit}); the journey binaries embed their build paths, so QA runs only against a build of the same commit`);
  }
  if (stored.to !== "build") throw refuse(`the gate answered for stage ${JSON.stringify(stored.to ?? null)}, not build`);
  if (!HEX64.test(stored.build_digest ?? "")) throw refuse("the gate gave no valid build_digest");
  const key = `journeys/${id}/listing.json`;
  const keeps = (ws) => (Array.isArray(ws?.stored) ? ws.stored : []).some((entry) => entry?.sha256 && Object.hasOwn(entry.sha256, key));
  if (!workspace) {
    // The gate derives the journeys step from journeys.toml, so the workspace that kept the journey is found, never configured.
    const found = Object.entries(stored.workspaces ?? {}).filter(([, ws]) => keeps(ws)).map(([name]) => name);
    if (found.length !== 1) throw refuse(`${found.length} gate workspaces keep ${key} for this commit (need exactly 1): the gate build must run the journeys step it derives from journeys.toml`);
    [workspace] = found;
  }
  const space = stored.workspaces?.[workspace];
  if (!space) throw refuse(`the gate has no workspace ${JSON.stringify(workspace)} for this commit`);
  if (Array.isArray(space.not_stored) && space.not_stored.length > 0) throw refuse(`workspace ${workspace} has steps not stored for this commit (${space.not_stored.join(", ")}): the gate build must pass first`);
  const holders = (Array.isArray(space.stored) ? space.stored : []).filter((entry) => entry?.sha256 && Object.hasOwn(entry.sha256, key));
  if (holders.length !== 1) throw refuse(`${holders.length} stored steps of workspace ${workspace} keep ${key} (need exactly 1): the gate build step must build ${id}`);
  const [step] = holders;
  if (typeof step.folder !== "string" || !path.isAbsolute(step.folder)) throw refuse(`the stored folder ${JSON.stringify(step.folder)} is not an absolute path`);
  const sums = {};
  for (const [rel, value] of Object.entries(step.sha256)) sums[String(rel).replaceAll("\\", "/")] = String(value);
  const requestId = path.basename(step.folder);
  if (!REQUEST_ID.test(requestId)) throw refuse(`the stored step key ${JSON.stringify(requestId)} is not a valid request id`);
  return { folder: step.folder, sums, requestId, buildDigest: stored.build_digest };
}

function readVerified({ folder, sums, rel, readFile }) {
  const want = sums[rel];
  if (!want || !HEX64.test(want)) throw refuse(`the gate holds no sha256 for ${rel}`);
  let bytes;
  try { bytes = readFile(path.join(folder, ...rel.split("/"))); } catch (error) { throw refuse(`${rel} cannot be read from the stored build (${error.message})`); }
  const actual = sha256(bytes);
  if (actual !== want) throw refuse(`${rel} is ${actual} on disk but the gate stored ${want}`);
  return bytes;
}

/**
 * Rewrite each compiler-artifact executable to the stored bin copy. Returns { listing, outputs, artifacts } with every output
 * hash-verified. `artifacts` is internal: one { original, stored, sha256 } per rewritten line, in line order, where `original` is the
 * absolute executable path Cargo reported, so a merge can tell a copy of the same executable from a different one.
 */
export function rewriteListing({ listingBytes, folder, sums, id, readFile }) {
  const outputs = new Map();
  const artifacts = [];
  const lines = [];
  for (const line of Buffer.from(listingBytes).toString("utf8").split(/\r?\n/)) {
    if (!line.trim()) continue;
    let message = null;
    if (line.trim().startsWith("{")) { try { message = JSON.parse(line); } catch { message = null; } }
    if (message?.reason === "compiler-artifact" && typeof message.executable === "string" && message.executable) {
      const name = path.basename(message.executable.replaceAll("\\", "/"));
      const rel = `journeys/${id}/bin/${name}`;
      const bytes = readVerified({ folder, sums, rel, readFile });
      const stored = path.join(folder, "journeys", id, "bin", name);
      outputs.set(stored, { path: stored, sha256: sha256(bytes) });
      artifacts.push({ original: message.executable, stored, sha256: sha256(bytes) });
      lines.push(JSON.stringify({ ...message, executable: stored }));
    } else lines.push(line);
  }
  if (outputs.size === 0) throw refuse(`the stored listing of ${id} names no executable`);
  return { listing: `${lines.join("\n")}\n`, outputs: [...outputs.values()], artifacts };
}

/** Private to this module and not enumerable, so it never reaches the written listing, the attestation or a deep comparison. */
const ARTIFACTS = Symbol("journeyArtifacts");
const canonical = (value) => JSON.stringify(value ?? null, (_key, inner) => (inner && typeof inner === "object" && !Array.isArray(inner) ? Object.fromEntries(Object.entries(inner).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) : inner));
/** What must agree for two stored copies to be the same Cargo executable besides its original path and digest. */
const artifactIdentity = (message) => canonical([message.package_id, message.manifest_path, message.target, message.profile, message.features]);
const isArtifactLine = (message) => message?.reason === "compiler-artifact" && typeof message.executable === "string" && message.executable !== "";

/** What the journey run reads from the gate's one shared build copy by path; overridable by `qa.journeys.prebuilt.guard`. */
export const DEFAULT_GUARD = ["rightkit-qa.toml", "package.json"];
const normalized = (bytes) => sha256(Buffer.from(bytes).toString("latin1").replaceAll("\r\n", "\n"));
/** One guard entry as a plain relative path below the app root. Absolute paths, drive letters, empty, `.` and `..` segments are refused. */
function guardPath(entry) {
  const rel = String(entry).replaceAll("\\", "/").replace(/\/+$/, "");
  if (!rel || rel.startsWith("/") || /^[A-Za-z]:/.test(rel) || rel.split("/").some((part) => part === "" || part === "." || part === "..")) throw refuse(`guard entry ${JSON.stringify(String(entry))} is not a plain relative path below the app root`);
  return rel;
}
/**
 * Where each artifact's crate sits in the build copy: { dir, rel, root }. A crate directly under the app root is `rel` = its folder
 * name, `root` = its parent (the `app_root_from` rule). A crate nested below the app root is named in `guard` by its exact relative
 * path (`hub/qa-e2e`, `qa/steps`): the package folder must end with that path, and the app root is what remains. Two guard entries
 * that both end the folder are ambiguous and refused.
 */
export function crateLocationsOf(listing, guard = []) {
  const nestedEntries = [...new Set(guard.map(guardPath))].filter((entry) => entry.includes("/"));
  return packageDirsOf(listing).map((dir) => {
    const slashed = dir.replaceAll("\\", "/");
    const named = nestedEntries.filter((entry) => slashed.endsWith(`/${entry}`));
    if (named.length > 1) throw refuse(`the crate folder ${dir} matches several guard entries (${named.join(", ")}); name its exact path below the app root once`);
    if (named.length === 0) return { dir, rel: path.basename(dir), root: path.dirname(dir) };
    const cut = dir.length - named[0].length - 1;
    let root = dir.slice(0, cut);
    if (!root || /^[A-Za-z]:$/.test(root)) root = dir.slice(0, cut + 1);
    return { dir, rel: named[0], root };
  });
}
/** The build copy roots the test binaries read at run time: the app root of each artifact's package folder; `guard` names nested crates. */
export function copyRootsOf(listing, guard = []) {
  return [...new Set(crateLocationsOf(listing, guard).map((location) => location.root))];
}
/** Each artifact's package folder (its crate: helpers, sources), which the run also reads by path. */
export function packageDirsOf(listing) {
  const roots = new Set();
  for (const line of String(listing).split(/\r?\n/)) {
    if (!line.trim().startsWith("{")) continue;
    let message = null;
    try { message = JSON.parse(line); } catch { continue; }
    if (message?.reason === "compiler-artifact" && message.executable && typeof message.manifest_path === "string") roots.add(path.dirname(message.manifest_path));
  }
  return [...roots];
}
/**
 * The gate keeps ONE build copy per repository and moves it between commits, and the test binaries read config files from it at run
 * time. A stored build of the right commit is therefore not enough: the files the run reads must still equal the sealed commit's.
 * Refuses on any difference or missing file. Line endings are normalised so a Windows checkout does not read as a change.
 */
export function verifyBuildCopy({ listing, repoRoot, commit, appSubpath, guard = DEFAULT_GUARD, spawn = spawnSync, readFile = (file) => readFileSync(file) }) {
  const roots = copyRootsOf(listing, guard);
  if (roots.length === 0) throw refuse("the listing names no package manifest_path, so the build copy the run reads cannot be located");
  const sub = String(appSubpath ?? "").replaceAll("\\", "/").replace(/^\/+|\/+$/g, "");
  const git = (args) => {
    const result = spawn("git", args, { cwd: repoRoot, windowsHide: true, maxBuffer: 256 * 1024 * 1024 });
    if (result.error || result.status !== 0) throw refuse(`git ${args[0]} failed while checking the build copy (${result.error?.message ?? String(result.stderr ?? "").trim()})`);
    return result.stdout;
  };
  const tracked = [];
  // The crate folders (by their exact path below the app root) are always guarded; every entry must match a tracked file, or the check would pass on nothing.
  const crates = crateLocationsOf(listing, guard).map((location) => location.rel);
  for (const entry of [...new Set([...guard.map(guardPath), ...crates])]) {
    const rel = [sub, entry].filter(Boolean).join("/");
    const files = Buffer.from(git(["ls-tree", "-r", "--name-only", "-z", commit, "--", rel])).toString("utf8").split("\0").filter(Boolean);
    if (!files.length) throw refuse(`guard entry ${entry} matches no file tracked at ${String(commit).slice(0, 12)} under ${sub || "the repository root"}; name what the journey run reads (a crate below the app root is named by its path, for example hub/qa-e2e)`);
    tracked.push(...files);
  }
  for (const root of roots) {
    for (const name of tracked) {
      const inApp = sub ? name.slice(sub.length + 1) : name;
      let have;
      try { have = readFile(path.join(root, ...inApp.split("/"))); } catch { throw refuse(`the gate's build copy no longer holds ${inApp} at ${root}: it was moved to another commit, so the journey binaries would read the wrong files; rebuild the gate at ${String(commit).slice(0, 12)}`); }
      if (normalized(have) !== normalized(git(["cat-file", "blob", `${commit}:${name}`]))) throw refuse(`the gate's build copy at ${root} holds a different ${inApp} than commit ${String(commit).slice(0, 12)}: it was moved to another commit, so the journey run would read the wrong files; rebuild the gate at the sealed commit`);
    }
  }
  return { roots, checked: tracked.length };
}

/** One journey's listing and attestation from the gate's stored answer. Pure apart from `readFile`. */
export function buildJourneyInput({ stored, commit, workspace, id, readFile = (file) => readFileSync(file) }) {
  const { folder, sums, requestId, buildDigest } = storedJourney(stored, { commit, workspace, id });
  const listingBytes = readVerified({ folder, sums, rel: `journeys/${id}/listing.json`, readFile });
  let meta;
  try { meta = JSON.parse(readVerified({ folder, sums, rel: `journeys/${id}/meta.json`, readFile }).toString("utf8")); } catch (error) { if (/refused/.test(error.message)) throw error; throw refuse(`journeys/${id}/meta.json is not JSON`); }
  if (meta?.id !== id || !Array.isArray(meta.command) || meta.command.length === 0 || meta.command.some((arg) => typeof arg !== "string")) throw refuse(`journeys/${id}/meta.json does not carry the build command of ${id}`);
  const { listing, outputs, artifacts } = rewriteListing({ listingBytes, folder, sums, id, readFile });
  const attestation = { schema: PREBUILT_SCHEMA, request_id: requestId, request_sha256: buildDigest, listing_sha256: sha256(Buffer.from(listing)), command: meta.command, outputs };
  const input = { id, listing, attestation };
  Object.defineProperty(input, ARTIFACTS, { value: artifacts, enumerable: false });
  return input;
}

/**
 * One listing per `journeys run`: several ids merge into one listing and one attestation, which needs one build command and one
 * gate build step. Ids that were built by different commands or different steps are refused, never blended.
 *
 * Ids kept by one build command can each hold a verified copy of the SAME Cargo executable (two journey ids, one command). The gate
 * stores a copy per id, so their listings name different paths for one artifact. Copies whose ORIGINAL executable path, digest and
 * package/target/profile identity all agree collapse to the first copy, in the listing and the attestation outputs alike; copies of
 * distinct originals stay distinct, and any disagreement over one original is refused.
 */
export function mergeJourneyInputs(inputs) {
  if (inputs.length === 0) throw refuse("no journey was selected");
  if (inputs.length === 1) return inputs[0];
  const [first] = inputs;
  for (const other of inputs) {
    if (JSON.stringify(other.attestation.command) !== JSON.stringify(first.attestation.command)) throw refuse(`${first.id} and ${other.id} declare different build commands; \`journeys run\` takes one listing, so name one build per run with --id`);
    if (other.attestation.request_id !== first.attestation.request_id) throw refuse(`${first.id} and ${other.id} were kept by different gate build steps; build them in one step`);
    if (other.attestation.schema !== PREBUILT_SCHEMA) throw refuse(`${other.id} carries attestation schema ${JSON.stringify(other.attestation.schema ?? null)}, not ${PREBUILT_SCHEMA}`);
    if (!HEX64.test(other.attestation.request_sha256 ?? "")) throw refuse(`${other.id} carries no valid request_sha256`);
    if (other.attestation.request_sha256 !== first.attestation.request_sha256) throw refuse(`${first.id} and ${other.id} carry different request_sha256 (${first.attestation.request_sha256} and ${other.attestation.request_sha256}); they were not built by one gate build`);
  }
  // Before any filtering: one attested output path may not carry two different digests, or the later would silently replace the earlier.
  const digests = new Map();
  for (const input of inputs) {
    for (const output of input.attestation.outputs) {
      const have = digests.get(output.path);
      if (have && have.sha256 !== output.sha256) throw refuse(`${have.id} and ${input.id} attest different digests (${have.sha256} and ${output.sha256}) for the output ${output.path}`);
      if (!have) digests.set(output.path, { id: input.id, sha256: output.sha256 });
    }
  }
  const lines = [];
  const seen = new Set();
  const originals = new Map();
  const kept = new Set();
  const dropped = new Set();
  let finished = null;
  for (const input of inputs) {
    const artifacts = input[ARTIFACTS] ?? null;
    let next = 0;
    for (const line of input.listing.split("\n")) {
      if (!line) continue;
      let message = null;
      try { message = JSON.parse(line); } catch { /* kept as is */ }
      if (message?.reason === "build-finished") { finished ??= line; continue; }
      if (artifacts && isArtifactLine(message)) {
        const artifact = artifacts[next++];
        if (artifact?.stored !== message.executable) throw refuse(`the listing of ${input.id} and its verified executables disagree about ${JSON.stringify(message.executable)}`);
        const identity = artifactIdentity(message);
        const held = originals.get(artifact.original);
        if (!held) {
          originals.set(artifact.original, { id: input.id, sha256: artifact.sha256, identity, stored: artifact.stored });
          kept.add(artifact.stored);
        } else {
          if (!path.isAbsolute(artifact.original)) throw refuse(`${held.id} and ${input.id} name the executable ${JSON.stringify(artifact.original)} by a relative path, which does not identify one executable; only an absolute original path can be deduplicated`);
          if (held.sha256 !== artifact.sha256) throw refuse(`${held.id} and ${input.id} hold different bytes (${held.sha256} and ${artifact.sha256}) for the executable ${artifact.original}`);
          if (held.identity !== identity) throw refuse(`${held.id} and ${input.id} describe the executable ${artifact.original} as different package, target or profile`);
          if (artifact.stored !== held.stored) dropped.add(artifact.stored);
          continue;
        }
      }
      if (!seen.has(line)) { seen.add(line); lines.push(line); }
    }
    if (artifacts && next !== artifacts.length) throw refuse(`the listing of ${input.id} and its verified executables disagree about how many there are`);
  }
  if (!finished) throw refuse("a merged listing has no build-finished message");
  const listing = `${[...lines, finished].join("\n")}\n`;
  const outputs = new Map();
  for (const input of inputs) for (const output of input.attestation.outputs) if (kept.has(output.path) || !dropped.has(output.path)) outputs.set(output.path, output);
  return { id: inputs.map((input) => input.id).join("+"), listing, attestation: { ...first.attestation, listing_sha256: sha256(Buffer.from(listing)), outputs: [...outputs.values()] } };
}

/** The full producer: ask the gate, verify, write `<outDir>/listing.json` and `<outDir>/attestation.json`. Returns their paths. */
export function prepareJourneyInput({ repoRoot, commit, workspace, ids, gateBin, outDir, appSubpath, guard, spawn = spawnSync, readFile, readCopyFile }) {
  if (!gateBin) throw refuse("no gate binary was located");
  if (!Array.isArray(ids) || ids.length === 0) throw refuse("no journey id was selected: the manifest declares no release-critical journey for this platform");
  if (!/^[0-9a-f]{40}$/i.test(String(commit))) throw refuse(`commit ${JSON.stringify(commit)} is not a full sha`);
  const stored = gateStored({ gateBin, repoRoot, commit, workspace, spawn });
  const merged = mergeJourneyInputs(ids.map((id) => buildJourneyInput({ stored, commit, workspace, id, ...(readFile ? { readFile } : {}) })));
  if (appSubpath !== undefined) verifyBuildCopy({ listing: merged.listing, repoRoot, commit, appSubpath, ...(guard ? { guard } : {}), spawn, ...(readCopyFile ? { readFile: readCopyFile } : {}) });
  mkdirSync(outDir, { recursive: true });
  const listing = path.join(outDir, "listing.json");
  const attestation = path.join(outDir, "attestation.json");
  writeFileSync(listing, merged.listing);
  writeFileSync(attestation, `${JSON.stringify(merged.attestation, null, 2)}\n`);
  return { listing, attestation, ids, request_id: merged.attestation.request_id };
}

/** The `--id` values of a journeys argv. */
export function journeyIdsOf(args = []) {
  const ids = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--id" && args[i + 1]) ids.push(String(args[++i]));
    else if (String(args[i]).startsWith("--id=")) ids.push(String(args[i]).slice("--id=".length));
  }
  return ids;
}

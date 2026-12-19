// `right-release journeys-build`: the gate step that compiles an app's adapter journeys and keeps the result as step outputs.
// Run as the gate step the gate (v0.6.7+) derives from the app's journeys.toml: cwd the manifest's folder, CARGO_TARGET_DIR set, and
// one --id per release-critical journey whose adapter builds that crate. No app writes this step. For each journey it runs the
// manifest build argv without its leading `rustright` (no shell), and writes under $CARGO_TARGET_DIR/journeys/<id>/:
//   listing.json   the compiler's JSON messages, byte for byte
//   bin/<name>     a copy of each executable the listing names (mode kept)
//   meta.json      { id, command }   (command = the build argv without `rustright`, which `qa-journeys-prebuilt.mjs` attests)
// `qa-journeys-prebuilt.mjs` reads these back out of the gate's stored build, so QA runs the gate-built bytes and compiles nothing.
import { chmodSync, copyFileSync, mkdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { loadTomlParse } from "./toml-parser.mjs";

export const BROKER_PROGRAM = "rustright";
const ID = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

/** The build argv a journey id's manifest entry declares, `rustright` dropped. Adapter journeys only. */
export function journeyBuildCommand(doc, id) {
  const journey = (Array.isArray(doc?.journey) ? doc.journey : []).find((entry) => String(entry?.id) === id);
  if (!journey) throw new Error(`journey ${id} is not declared in the manifest`);
  if (journey.runner !== "adapter" || !journey.adapter) throw new Error(`journey ${id} is not an adapter journey (runner ${JSON.stringify(journey.runner ?? null)}); journeys-build builds adapter journeys only`);
  const adapter = (Array.isArray(doc.adapter) ? doc.adapter : []).find((entry) => String(entry?.name) === String(journey.adapter));
  if (!adapter || !Array.isArray(adapter.build) || adapter.build.length === 0) throw new Error(`journey ${id}: adapter ${journey.adapter} declares no build argv`);
  const build = adapter.build.map(String);
  if (build[0] !== BROKER_PROGRAM) throw new Error(`journey ${id}: adapter ${journey.adapter} build must start with \`${BROKER_PROGRAM}\` (got ${JSON.stringify(build[0])}); the manifest build is the attested command`);
  const rest = build.slice(1);
  if (rest.length === 0) throw new Error(`journey ${id}: adapter ${journey.adapter} build has nothing after \`${BROKER_PROGRAM}\``);
  return rest;
}

/** Every executable the JSON listing names (compiler-artifact messages), in order; the listing must end in a successful build. */
export function listingExecutables(bytes) {
  const executables = [];
  let finished = null;
  for (const line of Buffer.from(bytes).toString("utf8").split(/\r?\n/)) {
    if (!line.trim().startsWith("{")) continue;
    let message;
    try { message = JSON.parse(line); } catch { continue; }
    if (message?.reason === "compiler-artifact" && typeof message.executable === "string" && message.executable) executables.push(message.executable);
    else if (message?.reason === "build-finished") finished = message.success === true;
  }
  if (finished !== true) throw new Error("the build output has no successful build-finished message");
  if (executables.length === 0) throw new Error("the build output names no executable: an empty build is never a journey build");
  return executables;
}

/** Build one journey and keep its listing and executables under `<targetDir>/journeys/<id>`. */
export function buildJourney({ id, doc, appRoot, targetDir, env, spawn = spawnSync, stderr = process.stderr }) {
  if (!ID.test(id)) throw new Error(`journey id ${JSON.stringify(id)} is not a plain id`);
  const command = journeyBuildCommand(doc, id);
  const result = spawn(command[0], command.slice(1), { cwd: appRoot, env, windowsHide: true, maxBuffer: 256 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"] });
  if (result.error) throw new Error(`journey ${id}: ${command[0]} did not start (${result.error.message})`);
  if (result.stderr?.length) stderr.write(result.stderr);
  if (result.status !== 0) throw new Error(`journey ${id}: \`${command.join(" ")}\` exited ${result.status}`);
  const listing = Buffer.from(result.stdout ?? "");
  const executables = listingExecutables(listing);
  const dir = path.join(targetDir, "journeys", id);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(path.join(dir, "bin"), { recursive: true });
  writeFileSync(path.join(dir, "listing.json"), listing);
  const names = new Map();
  for (const exe of [...new Set(executables)]) {
    const name = path.basename(exe);
    if (names.has(name)) throw new Error(`journey ${id}: two executables share the name ${name} (${names.get(name)}, ${exe}); bin/<name> would be ambiguous`);
    names.set(name, exe);
    const target = path.join(dir, "bin", name);
    copyFileSync(exe, target);
    chmodSync(target, statSync(exe).mode & 0o777);
  }
  writeFileSync(path.join(dir, "meta.json"), `${JSON.stringify({ id, command }, null, 2)}\n`);
  return { id, dir, command, executables: [...names.keys()] };
}

const MANIFEST_PLATFORMS = { mac: "macos", macos: "macos", win: "windows", windows: "windows", linux: "linux" };
/** The manifest platform name (`macos` | `windows` | `linux`) for a right-release or manifest spelling, or null. */
export const manifestPlatform = (platform) => MANIFEST_PLATFORMS[String(platform ?? "").toLowerCase()] ?? null;

/** The release-critical journeys a platform's release must pass, in manifest order: what QA runs when qa.journeys names no --id (the gate builds the same set). */
export function criticalJourneyIds(doc, platform) {
  const want = manifestPlatform(platform);
  if (!want) throw new Error(`platform ${JSON.stringify(platform)} is not mac, win or linux`);
  const ids = (Array.isArray(doc?.journey) ? doc.journey : [])
    .filter((j) => j?.release_critical === true && Array.isArray(j.platforms) && j.platforms.map(String).includes(want))
    .map((j) => String(j.id));
  if (ids.length === 0) throw new Error(`the manifest declares no release_critical journey for ${want}: zero critical journeys is never a pass`);
  return ids;
}

export function parseArgs(args) {
  const out = { manifest: "journeys.toml", ids: [] };
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--manifest") out.manifest = args[++i] ?? "";
    else if (arg.startsWith("--manifest=")) out.manifest = arg.slice("--manifest=".length);
    else if (arg === "--id") out.ids.push(args[++i] ?? "");
    else if (arg.startsWith("--id=")) out.ids.push(arg.slice("--id=".length));
    else throw new Error(`unknown argument: ${arg}`);
  }
  if (!out.manifest) throw new Error("--manifest needs a value");
  if (out.ids.length === 0 || out.ids.some((id) => !id)) throw new Error("at least one --id <journey id> is required (the gate names the crate's release-critical journeys)");
  return out;
}

export function main(args, { env = process.env, cwd = process.cwd(), spawn = spawnSync, out = (m) => process.stdout.write(`${m}\n`) } = {}) {
  const { manifest, ids } = parseArgs(args);
  if (!env.CARGO_TARGET_DIR) throw new Error("CARGO_TARGET_DIR is not set: this runs as a gate step, which keeps that folder as its output");
  const manifestFile = path.resolve(cwd, manifest);
  const doc = loadTomlParse()(readFileSync(manifestFile, "utf8"));
  const built = ids.map((id) => buildJourney({ id, doc, appRoot: path.dirname(manifestFile), targetDir: path.resolve(cwd, env.CARGO_TARGET_DIR), env, spawn }));
  for (const item of built) out(`journeys-build: ${item.id} -> ${item.dir} (${item.executables.join(", ")})`);
  return built;
}

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  try { main(process.argv.slice(2)); } catch (error) { console.error(`right-release journeys-build: ${error.message}`); process.exit(1); }
}

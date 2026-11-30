import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";

export const PINS_SCHEMA = "rightkit.broker-pins/1";
export const PINS_DIR = "pins";
export const PIPELINE_FILE = "ci/rk-pipeline.json";
export const PIPELINE_SCHEMA = "rk-pipeline.v1";

export class BrokerPinsError extends Error {
  constructor(code, message) { super(message); this.name = "BrokerPinsError"; this.code = code; }
}
const fail = (code, message) => { throw new BrokerPinsError(code, message); };
const sha256 = (data) => crypto.createHash("sha256").update(data).digest("hex");
const HEX = /^(?:[0-9a-f]{2})+$/;

export const BROKER_PLATFORMS = Object.freeze(["darwin", "win32", "linux"]);

export const pinsFile = ({ dataRoot, platform = process.platform }) => {
  if (!dataRoot || !path.isAbsolute(dataRoot)) fail("RK_BROKER_PINS_ROOT", "the managed data root must be an absolute path");
  if (!BROKER_PLATFORMS.includes(platform)) fail("RK_BROKER_PINS_PLATFORM", `${platform} is not a broker host (${BROKER_PLATFORMS.join(", ")} only)`);
  return path.join(dataRoot, PINS_DIR, `broker-${platform}.json`);
};

export function validatePins(pins, label = "the broker pins") {
  const bad = (why) => fail("RK_BROKER_PINS_INVALID", `${label}: ${why}`);
  if (pins === null || typeof pins !== "object" || Array.isArray(pins)) bad("not an object");
  const { host, keyId, publicKey, brokerDigest } = pins;
  if (typeof host !== "string" || !host.trim()) bad("host is missing");
  if (typeof publicKey !== "string" || !HEX.test(publicKey) || publicKey.length !== 130 || !publicKey.startsWith("04")) bad("publicKey is not an uncompressed SEC1 P-256 point in lowercase hex");
  if (typeof keyId !== "string" || keyId !== sha256(Buffer.from(publicKey, "hex"))) bad("keyId is not the sha256 of the public key");
  if (typeof brokerDigest !== "string" || !/^[0-9a-f]{64}$/.test(brokerDigest)) bad("brokerDigest is not a sha256 in lowercase hex");
  return { host, keyId, publicKey, brokerDigest };
}

const isLink = (meta) => meta.isSymbolicLink();

export function readEnrolledPins({ dataRoot, platform = process.platform }) {
  const file = pinsFile({ dataRoot, platform });
  let meta;
  try { meta = fs.lstatSync(file); } catch (e) { if (e.code === "ENOENT") return null; throw e; }
  if (isLink(meta) || !meta.isFile()) fail("RK_BROKER_PINS_INVALID", `${file} is not a regular file`);
  const dir = fs.lstatSync(path.dirname(file));
  if (isLink(dir) || !dir.isDirectory()) fail("RK_BROKER_PINS_INVALID", `${path.dirname(file)} is not a real directory`);
  if (process.platform !== "win32" && (meta.mode & 0o022 || dir.mode & 0o022)) fail("RK_BROKER_PINS_INVALID", `${file} or its directory is writable by group or others`);
  let record;
  try { record = JSON.parse(fs.readFileSync(file, "utf8")); } catch (e) { fail("RK_BROKER_PINS_INVALID", `${file} is not JSON (${e.message})`); }
  if (record?.schema !== PINS_SCHEMA) fail("RK_BROKER_PINS_INVALID", `${file} is not a ${PINS_SCHEMA} record`);
  if (record.platform !== platform) fail("RK_BROKER_PINS_INVALID", `${file} is the record of ${record.platform}, not ${platform}`);
  return { ...validatePins(record, file), source: "enrolled", file };
}

const git = (spawn, cwd, args) => {
  const r = spawn("git", args, { cwd, encoding: "utf8" });
  if (r.error || r.status !== 0) return null;
  return String(r.stdout ?? "").trim();
};

export function readGateRevisionPipeline({ gateFile, checkout, spawn = spawnSync, realpath = (p) => fs.realpathSync.native(p), exists = (p) => fs.existsSync(p), env = process.env }) {
  const here = path.dirname(gateFile);
  if (!env.GIT_DIR && !env.GIT_WORK_TREE) {
    const starts = [here]; try { const real = realpath(here); if (real !== here) starts.push(real); } catch {  }
    let found = false;
    for (const start of starts) { for (let at = start; ; at = path.dirname(at)) { if (exists(path.join(at, ".git"))) { found = true; break; } if (path.dirname(at) === at) break; } if (found) break; }
    if (!found) return null;
  }
  const top = git(spawn, here, ["rev-parse", "--show-toplevel"]);
  if (!top) return null;
  let same = false;
  try { same = realpath(top) === realpath(checkout); } catch { same = false; }
  if (!same) return null;
  const revision = git(spawn, here, ["rev-parse", "--verify", "HEAD^{commit}"]);
  if (!revision || !/^[0-9a-f]{40,64}$/.test(revision)) fail("RK_BROKER_PINS_INVALID", "the running gate's revision cannot be read");
  const blob = spawn("git", ["show", `${revision}:${PIPELINE_FILE}`], { cwd: here, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  if (blob.error || blob.status !== 0) return null;
  let pipeline;
  try { pipeline = JSON.parse(String(blob.stdout)); } catch (e) { fail("RK_BROKER_PINS_INVALID", `${PIPELINE_FILE} at the gate's revision ${revision.slice(0, 12)} is not JSON (${e.message})`); }
  if (pipeline?.schema !== PIPELINE_SCHEMA) fail("RK_BROKER_PINS_INVALID", `${PIPELINE_FILE} at the gate's revision is not ${PIPELINE_SCHEMA}`);
  return { pipeline, revision };
}

export function readGateRevisionPins({ gateFile, checkout, platform = process.platform, spawn = spawnSync, realpath = (p) => fs.realpathSync.native(p) }) {
  const read = readGateRevisionPipeline({ gateFile, checkout, spawn, realpath });
  if (!read) return null;
  const entry = read.pipeline.attestation?.[platform];
  if (!entry) return null;
  return { ...validatePins(entry, `${PIPELINE_FILE} (${platform}) at the gate's revision ${read.revision.slice(0, 12)}`), source: "rk-pipeline", revision: read.revision };
}

export function loadBrokerPins({ dataRoot, platform = process.platform, gateFile, checkout, spawn, realpath }) {
  const enrolled = readEnrolledPins({ dataRoot, platform });
  if (enrolled) return enrolled;
  const fallback = gateFile && checkout ? readGateRevisionPins({ gateFile, checkout, platform, spawn, realpath }) : null;
  if (fallback) return fallback;
  return fail("RK_BROKER_PINS_MISSING", `no broker enrollment for ${platform} (${pinsFile({ dataRoot, platform })}), and this is not the RightKit checkout whose gate revision carries ${PIPELINE_FILE} pins; enroll the host's broker explicitly, the gate never enrolls one itself`);
}

export function enrollBrokerPins({ dataRoot, platform = process.platform, host, keyId, publicKey, brokerDigest, rotate = false, now = () => new Date() }) {
  const pins = validatePins({ host, keyId, publicKey, brokerDigest }, "the enrollment");
  const file = pinsFile({ dataRoot, platform });
  const dir = path.dirname(file);
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const meta = fs.lstatSync(dir);
  if (isLink(meta) || !meta.isDirectory()) fail("RK_BROKER_PINS_INVALID", `${dir} is not a real directory`);
  let existing = null;
  try { existing = readEnrolledPins({ dataRoot, platform }); } catch (e) { if (!rotate) throw e; }
  if (existing && !rotate) fail("RK_BROKER_PINS_EXISTS", `${file} already enrolls key ${existing.keyId.slice(0, 12)}; replacing it is a rotation (pass rotate: true)`);
  const record = { schema: PINS_SCHEMA, platform, ...pins, enrolledAt: now().toISOString(), ...(existing ? { rotatedFrom: { keyId: existing.keyId, brokerDigest: existing.brokerDigest } } : {}) };
  const tmp = `${file}.${crypto.randomUUID()}.tmp`;
  fs.writeFileSync(tmp, `${JSON.stringify(record, null, 2)}\n`, { flag: "wx", mode: 0o600 });
  try { fs.renameSync(tmp, file); } finally { fs.rmSync(tmp, { force: true }); }
  return { file, record, rotated: Boolean(existing) };
}

export function main(argv, { out = (m) => process.stdout.write(`${m}\n`), err = (m) => process.stderr.write(`${m}\n`) } = {}) {
  const [command, ...rest] = argv;
  const opt = (name) => { const i = rest.indexOf(name); return i < 0 ? undefined : rest[i + 1]; };
  try {
    const dataRoot = opt("--data-root"); const platform = opt("--platform") ?? process.platform;
    if (command === "enroll") {
      const r = enrollBrokerPins({ dataRoot, platform, host: opt("--host"), keyId: opt("--key-id"), publicKey: opt("--public-key"), brokerDigest: opt("--broker-digest"), rotate: rest.includes("--rotate") });
      out(`enrolled ${r.record.platform} ${r.record.host} key ${r.record.keyId} in ${r.file}${r.rotated ? " (rotation)" : ""}`);
      return 0;
    }
    if (command === "show") {
      const pins = readEnrolledPins({ dataRoot, platform });
      out(pins ? JSON.stringify(pins) : "no enrollment");
      return pins ? 0 : 1;
    }
    err("usage: broker-pins.mjs enroll|show --platform <darwin|win32|linux> --data-root <dir> [--host H --key-id K --public-key P --broker-digest D [--rotate]]");
    return 2;
  } catch (e) { err(`${e.code ?? "error"}: ${e.message}`); return 1; }
}

if (process.argv[1] && (() => { try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })()) process.exit(main(process.argv.slice(2)));

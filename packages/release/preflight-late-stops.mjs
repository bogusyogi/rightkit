import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { cargoIndexUrl, cargoIndexVersionState } from "./cargo-registry-readback.mjs";
import { signingAgentStatus } from "./signing-agent-install.mjs";

// The causes that stopped app releases late, asked before anything is built or uploaded. Each question goes through the client that the
// publication itself uses, and is a read: a GET of a registry, a list of the app's own prefix in the store, the signing agent's health.
// A question that gets no answer is "not checked", said as a warning, never as a pass.

const ok = (name, detail) => ({ name, status: "ok", detail });
const warn = (name, detail, fix = null) => ({ name, status: "warn", detail, fix });
const fail = (name, detail, fix = null) => ({ name, status: "fail", detail, fix });

export const REGISTRY_READ_MS = 15_000;
export const STORE_READ_MS = 30_000;

const EXACT_VERSION = /^=?\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const DEP_SECTION = /^\[(?:[^\]]*\.)?(?:dependencies|build-dependencies|dev-dependencies)(?:\.([A-Za-z0-9_-]+))?\]$/;

// Exact pins of the app: package.json dependencies written as one version (no range), and Cargo dependencies written as one version.
// The release tool is one of the package.json pins, so a release tool that no registry has is named like any other.
export function exactPins({ packageJson = null, cargoToml = null } = {}) {
  const pins = [];
  if (packageJson) {
    let parsed = {};
    try { parsed = JSON.parse(packageJson); } catch { parsed = {}; }
    for (const field of ["dependencies", "devDependencies", "optionalDependencies"]) {
      for (const [name, range] of Object.entries(parsed[field] ?? {})) {
        if (typeof range === "string" && EXACT_VERSION.test(range)) pins.push({ file: "package.json", ecosystem: "npm", name, version: range.replace(/^=/, "") });
      }
    }
  }
  if (cargoToml) {
    let section = "";
    let sectionName = null;
    for (const raw of String(cargoToml).split(/\r?\n/)) {
      const line = raw.replace(/\s+#.*$/, "").trim();
      if (line.startsWith("[")) {
        section = line;
        sectionName = DEP_SECTION.exec(line)?.[1] ?? null;
        continue;
      }
      if (!section || !DEP_SECTION.test(section)) continue;
      if (sectionName) {
        const version = /^version\s*=\s*"([^"]+)"/.exec(line);
        if (version && EXACT_VERSION.test(version[1])) pins.push({ file: "Cargo.toml", ecosystem: "cargo", name: sectionName, version: version[1].replace(/^=/, "") });
        continue;
      }
      const entry = /^([A-Za-z0-9_-]+)\s*=\s*(?:\{[^}]*?\bversion\s*=\s*)?"([^"]+)"/.exec(line);
      if (entry && EXACT_VERSION.test(entry[2])) pins.push({ file: "Cargo.toml", ecosystem: "cargo", name: entry[1], version: entry[2].replace(/^=/, "") });
    }
  }
  return pins;
}

// The registry's answer about one pin, from a GET: "live", "yanked" (a new build cannot take it) or "missing". Throws when no answer comes.
export async function pinState(pin, httpGet) {
  if (pin.ecosystem === "cargo") {
    const response = await httpGet(cargoIndexUrl(pin.name), { timeoutMs: REGISTRY_READ_MS });
    if (response.status === 404) return "missing";
    if (response.status !== 200) throw new Error(`the crate index answered HTTP ${response.status}`);
    return cargoIndexVersionState(response.body, pin.version);
  }
  const response = await httpGet(`https://registry.npmjs.org/${encodeURIComponent(pin.name)}/${pin.version}`, { timeoutMs: REGISTRY_READ_MS });
  if (response.status === 404) return "missing";
  if (response.status === 200) return "live";
  throw new Error(`the npm registry answered HTTP ${response.status}`);
}

export async function checkPins(pins, httpGet) {
  const result = { live: [], missing: [], unknown: [] };
  for (const pin of pins) {
    try {
      const state = await pinState(pin, httpGet);
      if (state === "live") result.live.push(pin);
      else result.missing.push({ pin, reason: state === "yanked" ? "yanked, so a new build cannot take it" : "no registry has it" });
    } catch (error) {
      result.unknown.push({ pin, reason: error instanceof Error ? error.message : String(error) });
    }
  }
  return result;
}

// The size of the last sealed release of this app: the newest sealed folder, every file in it.
export function lastSealedBytes({ sealedDir, app, exists = existsSync, list = readdirSync, stat = statSync }) {
  if (!exists(sealedDir)) return null;
  let folders;
  try { folders = list(sealedDir).filter((entry) => entry.startsWith(`${app}-`)); }
  catch { return null; }
  if (!folders.length) return null;
  const newest = folders.map((entry) => ({ entry, mtime: stat(path.join(sealedDir, entry)).mtimeMs })).sort((a, b) => b.mtime - a.mtime)[0];
  const total = (dir) => list(dir, { withFileTypes: true }).reduce((sum, item) => {
    const full = path.join(dir, item.name);
    return sum + (item.isDirectory() ? total(full) : stat(full).size);
  }, 0);
  try { return total(path.join(sealedDir, newest.entry)); }
  catch { return null; }
}

// Free space must cover twice the last release: a release copies, packages and signs what it sealed before.
export const DISK_HEADROOM_FACTOR = 2;

export function diskAgainstLastRelease({ freeGb, lastBytes }) {
  if (freeGb === null || freeGb === undefined) return warn("disk-release", "free disk space could not be read; the size of the last release is not compared", null);
  if (!lastBytes) return ok("disk-release", `${freeGb.toFixed(1)}GB free; no sealed release of this app on record to compare with`);
  const needGb = (lastBytes * DISK_HEADROOM_FACTOR) / 1024 ** 3;
  if (freeGb < needGb) {
    return fail("disk-release", `${freeGb.toFixed(1)}GB free, but the last release was ${(lastBytes / 1024 ** 3).toFixed(2)}GB and needs ${needGb.toFixed(1)}GB`, "free space on the build drive before the release starts");
  }
  return ok("disk-release", `${freeGb.toFixed(1)}GB free, the last release needs ${needGb.toFixed(1)}GB`);
}

// Tools that the release runs by name, looked up on PATH without running them.
export const REQUIRED_TOOLS = Object.freeze({
  mac: ["xcrun", "codesign", "hdiutil", "ditto"],
  win: ["powershell"],
});

export function toolOnPath(name, { env = process.env, platform = process.platform, exists = existsSync } = {}) {
  const dirs = String(env.PATH ?? env.Path ?? "").split(platform === "win32" ? ";" : ":").filter(Boolean);
  const names = platform === "win32" ? [name, `${name}.exe`] : [name];
  return dirs.some((dir) => names.some((candidate) => exists(path.join(dir, candidate))));
}

export function missingTools(platform, onPath) {
  return (REQUIRED_TOOLS[platform] ?? []).filter((tool) => !onPath(tool));
}

// Untracked and changed files in the app's checkout (porcelain -z output) stop a release late: the source gate refuses them.
// The release's own state folder is not the app's source.
export function checkoutProblems(porcelain) {
  return String(porcelain).split("\0").filter(Boolean).map((entry) => entry.slice(3)).filter((file) => !file.startsWith(".right-release/"));
}

export function gitPorcelain(repoRoot) {
  const result = spawnSync("git", ["-C", repoRoot, "status", "--porcelain", "-z", "--untracked-files=all"], { encoding: "utf8", windowsHide: true });
  return result.status === 0 ? String(result.stdout ?? "") : null;
}

// The default GET: the publication's own fetch, with a time limit, redirects refused and the body read in full.
export function defaultHttpGet(fetchImpl = fetch) {
  return async (url, { timeoutMs = REGISTRY_READ_MS } = {}) => {
    const response = await fetchImpl(url, { method: "GET", redirect: "error", cache: "no-store", headers: { accept: "*/*", "user-agent": "rightkit-release" }, signal: AbortSignal.timeout(timeoutMs) });
    return { status: response.status, body: await response.text() };
  };
}

// A read-only question of the app's own prefix in the store, through the same signed client the publication uses. It proves that the
// bucket answers a list of the app's installers; it does not prove the right to write, which the store offers no harmless question for.
export const STORE_QUESTION = Object.freeze({ bucket: "rightapps-downloads", folders: { mac: "mac", win: "windows" } });

export function storePrefix(app, platform) {
  return `${app}/installers/${STORE_QUESTION.folders[platform]}/`;
}

export async function defaultStoreProbe({ app, platform, fetchImpl = fetch, resolveToken }) {
  const { resolveCloudflareApiToken } = await import("./protected-credentials.mjs");
  const { deriveR2S3Credentials, listObjectsUnder } = await import("./r2-s3-multipart.mjs");
  const token = resolveToken ? resolveToken() : resolveCloudflareApiToken({ required: true });
  const credentials = await deriveR2S3Credentials(token, { fetchImpl });
  const count = await listObjectsUnder({ bucket: STORE_QUESTION.bucket, prefix: storePrefix(app, platform), credentials, fetchImpl });
  return { count };
}

// One list of every late-stop cause for this release, so that one run names all of them. Questions that get no answer are warnings.
export async function lateStopChecks({
  appRoot, repoRoot = appRoot, platform, app = null, config = {}, sealedDir = null, freeGb = null, deps = {},
}) {
  const checks = [];
  const { fetchImpl = fetch, exists = existsSync } = deps;
  const httpGet = deps.httpGet ?? defaultHttpGet(fetchImpl);
  const read = (file) => { try { return readFileSync(file, "utf8"); } catch { return null; } };

  if (appRoot) {
    const pins = exactPins({
      packageJson: read(path.join(appRoot, "package.json")),
      cargoToml: [read(path.join(appRoot, "Cargo.toml")), read(path.join(appRoot, "src-tauri", "Cargo.toml"))].filter(Boolean).join("\n"),
    });
    if (pins.length === 0) checks.push(ok("pins", "no exact pins to ask the registries about"));
    else {
      const answer = await checkPins(pins, httpGet);
      if (answer.missing.length) {
        checks.push(fail("pins", answer.missing.map(({ pin, reason }) => `${pin.name}@${pin.version} (${pin.file}): ${reason}`).join("; "), "publish that version first, or pin one the registry has"));
      } else if (answer.unknown.length) {
        checks.push(warn("pins", `${answer.unknown.length} pin(s) not checked, no answer from the registry: ${answer.unknown.map(({ pin, reason }) => `${pin.name}@${pin.version} (${reason})`).join("; ")}`, null));
      } else checks.push(ok("pins", `${answer.live.length} exact pin(s) are live`));
    }
  }

  if (platform === "mac" || platform === "win") {
    const store = storePrefix(app, platform);
    try {
      const probe = deps.storeProbe ? await deps.storeProbe() : await defaultStoreProbe({ app, platform, fetchImpl, resolveToken: deps.resolveToken });
      checks.push(ok("upload-key", `the store answered a list of ${STORE_QUESTION.bucket}/${store} (${probe.count} key(s) shown, at most one asked). Read only. Not asked: the right to write, and the RightApps release token (its only route registers and is not a read)`));
    } catch (error) {
      const status = error?.status ?? /HTTP (\d{3})/.exec(String(error?.message ?? ""))?.[1];
      if (status !== undefined && status !== null && /^(401|403)$/.test(String(status))) {
        checks.push(fail("upload-key", `the store refused the read of ${STORE_QUESTION.bucket}/${store} with HTTP ${status}; the key has no right the store accepts`, "ask the store owner for a key with the right to publish this app"));
      } else {
        checks.push(warn("upload-key", `not checked, no answer from the store for ${STORE_QUESTION.bucket}/${store}: ${error instanceof Error ? error.message : String(error)}`, null));
      }
    }
  }

  if (platform === "mac") {
    try {
      const status = deps.signingAgent ? await deps.signingAgent() : signingAgentStatus();
      checks.push(status?.running
        ? ok("signing-agent", "the signing agent answers its health request")
        : fail("signing-agent", `the signing agent does not answer${status?.code ? ` (${status.code})` : ""}`, "start the Mac signing agent before the release"));
    } catch (error) {
      checks.push(warn("signing-agent", `not checked, the agent's status could not be asked: ${error instanceof Error ? error.message : String(error)}`, null));
    }
  }

  const probe = deps.onPath ?? ((name) => toolOnPath(name, { env: deps.env ?? process.env, exists }));
  const absent = missingTools(platform, probe);
  checks.push(absent.length
    ? fail("tools", `not on PATH: ${absent.join(", ")}`, "install the missing tools; the release runs them by name")
    : ok("tools", `${(REQUIRED_TOOLS[platform] ?? []).length} tool(s) on PATH`));

  if (sealedDir !== null) {
    checks.push(diskAgainstLastRelease({ freeGb, lastBytes: lastSealedBytes({ sealedDir, app, exists }) }));
  }

  const status = typeof deps.porcelain === "function" ? deps.porcelain(repoRoot) : gitPorcelain(repoRoot);
  if (status === null || status === undefined) checks.push(warn("checkout", "the checkout's state was not read in this run", null));
  else {
    const files = checkoutProblems(status);
    checks.push(files.length
      ? fail("checkout", `${files.length} untracked or changed file(s): ${files.slice(0, 10).join(", ")}`, "commit or park these files; the release refuses them at the source gate")
      : ok("checkout", "the checkout is clean"));
  }

  // The QA part is the release config's qa entry: the same entry the QA stage reads. Without it the release goes on; QA informs and stops nothing.
  checks.push(config.qa !== undefined && config.qa !== null
    ? ok("qa", "the release config has a qa part")
    : warn("qa", "no qa part in the release config: blocked, not a stop; the release goes on", null));
  return checks;
}

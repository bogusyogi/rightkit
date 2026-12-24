// What a Tauri app's own manifests must agree on, where a disagreement still compiles. Moved from an app's manifest checker.
// Each rule fires only on a state that is broken in any app; a value it cannot read (computed, overridden on a command
// line, or set per platform) is left alone. Reads the committed files only.
import path from "node:path";
import { readBytes } from "./run-files.mjs";
import { discoverApps, scanJs } from "./shell-contract.mjs";

const readText = (root, rel) => readBytes(root, rel)?.toString("utf8").replace(/^\uFEFF/, "") ?? null;
const readJson = (root, rel) => { try { return JSON.parse(readText(root, rel)); } catch { return null; } };
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const join = (dir, rel) => (dir ? `${dir}/${rel}` : rel);
const SEMVER = /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$/;

/** `version = "x"` of the `[package]` table; null when it is inherited from the workspace or absent. */
function packageVersion(toml) {
  const table = /^[ \t]*\[package\][ \t]*(?:#.*)?$([\s\S]*?)(?=^[ \t]*\[|(?![\s\S]))/m.exec(toml ?? "")?.[1] ?? "";
  return /^[ \t]*version[ \t]*=[ \t]*["']([^"']+)["']/m.exec(table)?.[1] ?? null;
}

/** The version the release is named after, for a JSON release config beside the app. `$fromToml` is left to Cargo.toml. */
function releaseVersion(root, app) {
  const file = app.releaseConfig;
  if (!file?.endsWith(".json") || file !== join(app.appRoot, "right-release.config.json")) return null;
  const node = readJson(root, file)?.version;
  if (typeof node === "string") return SEMVER.test(node) ? { value: node, from: file } : null;
  const spec = node?.$fromJson;
  if (typeof spec?.file !== "string" || typeof spec.pointer !== "string") return null;
  const source = path.posix.normalize(join(app.appRoot, spec.file.replaceAll("\\", "/")));
  let value = readJson(root, source);
  for (const key of spec.pointer.split("/").slice(1)) value = value?.[key.replaceAll("~1", "/").replaceAll("~0", "~")];
  return typeof value === "string" && SEMVER.test(value) ? { value, from: source } : null;
}

function appVersion({ root, files }) {
  const out = [];
  for (const app of discoverApps({ root, files })) {
    const version = app.conf.json?.version;
    if (typeof version !== "string" || !SEMVER.test(version)) continue;
    if (app.platforms.some((p) => p.json?.version !== undefined)) continue;
    const add = (other, from, why) => out.push({
      file: app.conf.file, subject: from,
      problem: `${app.conf.file}: version ${version} but ${from} says ${other}: ${why}`,
      fix: `set one version in ${app.conf.file} and ${from}`,
    });
    const cargo = app.cargoToml && packageVersion(readText(root, app.cargoToml));
    if (cargo && cargo !== version) add(cargo, app.cargoToml, "the bundle carries one and the binary (CARGO_PKG_VERSION) reports the other");
    const release = releaseVersion(root, app);
    if (release && release.value !== version) add(release.value, release.from, "the release is named after a version the installed app does not report");
  }
  return out;
}

// Only plugins whose every renderer call goes over IPC: plugin-os answers platform() and its kin with no grant.
const GRANTED_PLUGINS = ["updater", "process"];
const PLUGIN = `["']@tauri-apps\\/plugin-(${GRANTED_PLUGINS.join("|")})["']`;
const STATIC_IMPORT = new RegExp(`\\bimport\\b(\\s+type\\b)?([^'";()]*?)\\bfrom\\s*${PLUGIN}`, "g");
const DYNAMIC_IMPORT = new RegExp(`(?:\\b(?:await|return)\\s+import\\s*\\(\\s*${PLUGIN}\\s*\\)|\\bimport\\s*\\(\\s*${PLUGIN}\\s*\\)\\s*\\.then\\b)`, "g");
const typesOnly = (clause) => {
  const named = /^\s*\{([^}]*)\}\s*$/.exec(clause)?.[1].split(",").map((s) => s.trim()).filter(Boolean);
  return named !== undefined && named.length > 0 && named.every((s) => /^type\s/.test(s));
};

/** The plugins a source file calls into: plugin name to line. */
function pluginImports(text) {
  const found = new Map();
  if (!text.includes("@tauri-apps/plugin-")) return found;
  const { code, skel } = scanJs(text);
  const real = (m) => /^(?:import|await|return)\b/.test(skel.slice(m.index, m.index + 6));
  const note = (name, index) => { if (!found.has(name)) found.set(name, code.slice(0, index).split("\n").length); };
  for (const m of code.matchAll(STATIC_IMPORT)) if (real(m) && !m[1] && !typesOnly(m[2])) note(m[3], m.index);
  for (const m of code.matchAll(DYNAMIC_IMPORT)) if (real(m)) note(m[1] ?? m[2], m.index);
  return found;
}

/** Every permission id the app's capabilities grant; null when one of them cannot be read. */
function grants(root, files, app) {
  const dir = join(app.confDir, "capabilities");
  if (files.some((f) => f.startsWith(`${dir}/`) && /\.(toml|json5)$/.test(f))) return null;
  const sources = app.capabilityFiles.map((f) => readJson(root, f));
  if (sources.includes(null)) return null;
  for (const target of app.targets()) sources.push(...(target.merged.app?.security?.capabilities ?? []).filter(isObject));
  const all = sources.flatMap((s) => (Array.isArray(s) ? s : Array.isArray(s?.capabilities) ? s.capabilities : [s]));
  if (all.length === 0) return null;
  return all.flatMap((c) => (Array.isArray(c?.permissions) ? c.permissions : [])).map((p) => (typeof p === "string" ? p : String(p?.identifier ?? "")));
}

function pluginGrant({ root, files }) {
  const out = [];
  for (const app of discoverApps({ root, files })) {
    const granted = grants(root, files, app);
    if (granted === null) continue;
    // A permission set of the app's own may carry the plugin's grant under another name.
    const sets = files.filter((f) => f.startsWith(`${join(app.confDir, "permissions")}/`)).map((f) => readText(root, f) ?? "").join("\n");
    const missing = new Set(GRANTED_PLUGINS.filter((name) => !granted.some((id) => id.startsWith(`${name}:`)) && !sets.includes(`"${name}:`)));
    for (const file of app.rendererFiles) {
      if (missing.size === 0) break;
      for (const [name, line] of pluginImports(readText(root, file) ?? "")) {
        if (!missing.delete(name)) continue;
        out.push({
          file, subject: `${app.confDir}:${name}`,
          problem: `${file}:${line} calls @tauri-apps/plugin-${name}, but no capability of ${app.conf.file} grants a ${name}: permission: Tauri refuses the call in the running app`,
          fix: `add "${name}:default" to a capability under ${join(app.confDir, "capabilities")}/`,
        });
      }
    }
  }
  return out;
}

const commandText = (hook) => (typeof hook === "string" ? hook : typeof hook?.script === "string" ? hook.script : "");
const LOCAL_DEV_URL = /^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\]):(\d+)(?:\/|$)/;

/** The Vite config at the app root and what its command lines leave to it; null when the app has none. */
function viteConfig(root, files, app) {
  const file = ["ts", "mts", "js", "mjs"].map((ext) => join(app.appRoot, `vite.config.${ext}`)).find((f) => files.includes(f));
  if (!file) return null;
  const { code, skel } = scanJs(readText(root, file) ?? "");
  if (/\bmergeConfig\b/.test(skel)) return null;
  const scripts = Object.values(readJson(root, join(app.appRoot, "package.json"))?.scripts ?? {}).filter((s) => typeof s === "string");
  const viteArguments = scripts.flatMap((s) => [...s.matchAll(/\bvite\b([^&|;]*)/g)].map((m) => m[1]));
  const hooks = app.targets().flatMap((t) => [t.merged.build?.beforeDevCommand, t.merged.build?.beforeBuildCommand]).map(commandText);
  const overridden = (flags) => [...viteArguments, ...hooks].some((s) => new RegExp(`(?:^|\\s)(?:${flags})(?:[\\s=]|$)`).test(s));
  return { file, code, skel, overridden };
}

/** The ports the config may serve on, Vite's default included; none when they cannot be read from it. */
function vitePorts({ skel, overridden }) {
  if (overridden("--port|--config|-c|--root") || /\bport\s*:(?!\s*\d+\s*(?:[,}\r\n]|$))/.test(skel) || /[{,]\s*port\s*[,}]/.test(skel)) return [];
  // A port set only for `hmr` or `preview` leaves the server on the default.
  const named = [...skel.matchAll(/\bport\s*:\s*(\d+)/g)].map((m) => m[1]);
  return named.length ? [...new Set([...named, "5173"])] : [];
}

/** The output folders the config names, or none when any of them is computed or the root moves. */
function viteOutDirs({ code, skel, overridden }) {
  if (overridden("--outDir|--config|-c|--root") || /\broot\s*[:,}]/.test(skel) || /[{,]\s*outDir\s*[,}]/.test(skel)) return [];
  const out = [];
  for (const m of skel.matchAll(/\boutDir\s*:\s*/g)) {
    const literal = /^(["'])([^"'$\\]+)\1\s*(?:[,}\r\n]|$)/.exec(code.slice(m.index + m[0].length));
    if (!literal) return [];
    out.push(literal[2]);
  }
  // An `outDir` set in one branch only leaves the default for the others.
  return out.length ? [...out, "dist"] : out;
}

function devWiring({ root, files }) {
  const out = [];
  for (const app of discoverApps({ root, files })) {
    const vite = viteConfig(root, files, app);
    if (!vite) continue;
    const ports = vitePorts(vite);
    const dirs = viteOutDirs(vite).map((d) => path.posix.normalize(join(app.appRoot, d)).replace(/\/$/, ""));
    const seen = new Set();
    for (const target of app.targets()) {
      const { devUrl, frontendDist } = target.merged.build ?? {};
      const port = typeof devUrl === "string" ? LOCAL_DEV_URL.exec(devUrl)?.[1] : undefined;
      if (port && ports.length && !ports.includes(port) && !seen.has(`port:${port}`)) {
        seen.add(`port:${port}`);
        out.push({ file: target.file, subject: `${app.confDir}:devUrl:${port}`, problem: `${target.file}: build.devUrl is on port ${port} but ${vite.file} serves on ${ports.join(", ")}: tauri dev waits for a server that never answers`, fix: `use one port in ${target.file} and ${vite.file}` });
      }
      if (typeof frontendDist !== "string" || /^[a-z]+:\/\//i.test(frontendDist) || !dirs.length || seen.has(`dist:${frontendDist}`)) continue;
      const dist = path.posix.normalize(join(app.confDir, frontendDist)).replace(/\/$/, "");
      if (dirs.some((dir) => dist === dir || dist.startsWith(`${dir}/`))) continue;
      seen.add(`dist:${frontendDist}`);
      out.push({ file: target.file, subject: `${app.confDir}:frontendDist:${frontendDist}`, problem: `${target.file}: build.frontendDist is ${dist} but ${vite.file} writes ${dirs.join(", ")}: the bundle takes a missing or stale frontend`, fix: `point build.frontendDist in ${target.file} at the folder ${vite.file} writes` });
    }
  }
  return out;
}

// A placeholders.json `npm` or `cargo` entry says a local file stands in for a package not yet published.
function placeholderStandIn({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => /(^|\/)placeholders\.json$/.test(f) && !/(^|\/)(node_modules|vendor|target)\//.test(f))) {
    const ledger = readJson(root, file);
    const dir = path.posix.dirname(file) === "." ? "" : path.posix.dirname(file);
    for (const [name, entry] of [ledger?.npm, ledger?.cargo].filter(isObject).flatMap(Object.entries)) {
      const standIn = entry?.standIn;
      if (typeof standIn !== "string" || /\s/.test(standIn) || !/[/.]/.test(standIn)) continue;
      const target = path.posix.normalize(join(dir, standIn)).replace(/\/$/, "");
      if (files.some((f) => f === target || f.startsWith(`${target}/`))) continue;
      out.push({ file, subject: `${file}:${name}`, problem: `${file}: placeholder ${name}: its stand-in ${standIn} is not a committed file`, fix: `delete the ${name} entry from ${file}, or restore ${standIn}` });
    }
  }
  return out;
}

export const APP_MANIFEST_RULES = Object.freeze([
  { id: "app-version", gap: "G34", run: appVersion },
  { id: "plugin-grant", gap: "G35", run: pluginGrant },
  { id: "dev-wiring", gap: "G36", run: devWiring },
  { id: "placeholder-stand-in", gap: "G37", run: placeholderStandIn },
]);

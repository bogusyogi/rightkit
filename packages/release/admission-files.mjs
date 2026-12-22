import path from "node:path";
import { createHash } from "node:crypto";
import { assertLegalReleaseContract } from "./legal-contract.mjs";
import { denyNamesFor } from "./release-switch-scan.mjs";
import { planSidecarStaging } from "./stage-sidecar.mjs";
import { assertGitHubRepository, isSuiteUpdaterApp } from "./github-updater-release.mjs";
import { validateAndroidTarget } from "./android-release.mjs";
import { assertNsisInPlaceUpgradeContract } from "./nsis-upgrade-contract.mjs";
import { dirtyBuildInputs } from "./release-invocation.mjs";
import { packageCommandOptional } from "./project-type.mjs";
import { planMediaSidecar, validateMediaSidecarConfig } from "./media-sidecar.mjs";
import { loadSidecarCatalog } from "./media-sidecar-catalog.mjs";
import { winPackageUpdaterDisabled } from "./win-package-recipe.mjs";

export const WINDOWS_NSIS_SIGNING_CONTRACT = "windows-raw-exe-authenticode-before-nsis-v1";
export const DISTRIBUTION_PROVIDERS = Object.freeze(["r2-rightapps", "github-releases"]);
const SAFE_APP = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const SAFE_VERSION = /^[A-Za-z0-9][A-Za-z0-9._+-]*$/;
const CURRENT_UPDATER_KEY = /\/updates\/(?:mac|windows)\/current\//;
const CURRENT_INSTALLER_KEY = /\/installers\/(?:mac|windows)\/current\//;
const VERSIONED_INSTALLER_KEY = /\/installers\/(?:mac|windows)\/versions\/[^/]+\/[^/]+$/;

const isNsis = (ctx) => ctx.platform === "win" && ctx.target?.signingContract === WINDOWS_NSIS_SIGNING_CONTRACT;
const asList = (value) => (Array.isArray(value) ? value : []);
const app = (ctx) => ctx.config?.app ?? "app";

const workdirOf = (ctx) => path.resolve(ctx.root, ctx.config?.workdir ?? ".");

function rustSources(ctx, dir) {
  if (!ctx.exists(dir)) return [];
  return ctx.fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const at = path.join(dir, entry.name);
    return entry.isDirectory() ? rustSources(ctx, at) : entry.name.endsWith(".rs") ? [at] : [];
  });
}

export const FILES_ROWS = Object.freeze([
  {
    id: "config-identity",
    tier: "files",
    needsTarget: false,
    run({ config }) {
      const found = [];
      if (config?.schema !== 1) found.push(`unsupported config schema: ${config?.schema ?? "<missing>"} (expected 1)`);
      if (!config?.app || !config?.version) found.push("release config must expose app and version");
      else if (!SAFE_APP.test(config.app) || !SAFE_VERSION.test(config.version)) found.push("app and version must be safe release-id components");
      return found;
    },
  },
  {
    id: "package-command",
    tier: "files",
    run(ctx) {
      if (ctx.platform === "android" || ctx.platform === "ios") return { na: "android and ios build without a package command" };
      if (ctx.target.package || packageCommandOptional(ctx.target, ctx.projectType(), { expanded: true })) return undefined;
      return [`${app(ctx)} has no ${ctx.platform} package command`];
    },
  },
  {
    id: "build-inputs",
    tier: "files",
    doctorOwned: true,
    run(ctx) {
      const inputs = ctx.buildInputs();
      return inputs.ok ? undefined : [inputs.error.message];
    },
  },
  {
    id: "dirty-inputs",
    tier: "files",
    doctorOwned: true,
    after: ["build-inputs"],
    run(ctx) {
      const inputs = ctx.buildInputs();
      if (!inputs.ok) return { skipped: "build-inputs is reported on its own" };
      if (ctx.releaseSource?.mode === "snapshot") return undefined;
      const dirty = dirtyBuildInputs(ctx.repoRoot, inputs.value.buildInputs, ctx.commit());
      return dirty.length > 0 ? [`dirty files can change the packaged app; resolve them before release:\n${dirty.map((file) => `- ${file}`).join("\n")}`] : undefined;
    },
  },
  {
    id: "input-key-collision",
    tier: "files",
    after: ["build-inputs"],
    run(ctx) {
      const inputs = ctx.buildInputs();
      if (!inputs.ok) return { skipped: "build-inputs is reported on its own" };
      const seen = new Set();
      const collided = new Set();
      for (const file of inputs.value.requiredInputs) {
        const key = path.relative(path.dirname(path.dirname(file)), file);
        if (seen.has(key)) collided.add(key);
        seen.add(key);
      }
      return [...collided].map((key) => `release inputs share the hash key ${key}; rename one so every input is sealed`);
    },
  },
  {
    id: "nsis-upgrade-contract",
    tier: "files",
    run(ctx) {
      if (ctx.platform !== "win" || ctx.rawTarget?.signingContract !== WINDOWS_NSIS_SIGNING_CONTRACT) return { na: "not a Windows NSIS target declared in the config" };
      try { assertNsisInPlaceUpgradeContract(ctx.root, ctx.rawTarget.nsisUpgradeContract); } catch (error) { return [error.message]; }
      return undefined;
    },
  },
  {
    id: "win-updater-artifacts",
    tier: "files",
    run(ctx) {
      if (!isNsis(ctx)) return { na: "not a Windows NSIS target" };
      if (winPackageUpdaterDisabled(ctx.rawTarget, ctx.target)) return undefined;
      return asList(ctx.target.updater?.artifacts).length > 0 ? undefined : [`${app(ctx)} win must declare updater.artifacts for post-code-signing minisign`];
    },
  },
  {
    id: "seal-routes",
    tier: "files",
    run(ctx) {
      const { target, platform, config } = ctx;
      const found = [];
      const declared = asList(target.artifacts);
      for (const entry of declared) {
        const file = typeof entry === "string" ? entry : entry?.file;
        if (typeof file !== "string" || !file) { found.push("target.artifacts entries must be paths or { file }"); break; }
      }
      const installers = asList(target.installer?.artifacts);
      const updaters = asList(target.updater?.artifacts);
      if (installers.length + updaters.length + declared.length === 0) found.push(`nothing to seal: declare installer.artifacts, updater.artifacts or artifacts for the ${platform} target`);
      for (const entry of [...installers, ...updaters]) {
        if (typeof entry?.file !== "string" || !entry.file) { found.push("installer and updater artifacts must each declare a file"); break; }
      }
      const minisign = updaters.length > 0 && target.updater?.kind !== "appinstaller";
      if (minisign) {
        const publicKey = config.distribution?.updaterPublicKey ?? config.distribution?.updaterPubkey ?? target.updater?.pubkey ?? target.updater?.publicKey;
        if (!isSuiteUpdaterApp(config.app) && (typeof publicKey !== "string" || !publicKey.trim())) found.push("updater public key is required to verify updater artifacts before sealing");
        for (const entry of updaters) {
          if (typeof entry?.signature !== "string" || !entry.signature) found.push(`updater artifact ${entry?.file} must declare the signature file sign-updater writes next to it`);
        }
      }
      const github = config.distribution?.provider === "github-releases";
      for (const entry of updaters) {
        if (entry?.key === undefined && !github) found.push(`updater artifact ${entry?.file} must declare the R2 route key (key); only github-releases names the route from the file`);
      }
      if (config.distribution?.provider === "r2-rightapps") {
        const patchTier = installers.length > 0;
        if (patchTier) {
          for (const entry of installers) {
            if (!CURRENT_INSTALLER_KEY.test(entry?.key)) found.push(`installer key must target the replaceable current R2 object, got: ${entry?.key}`);
            if (entry?.versionedKey !== undefined && !VERSIONED_INSTALLER_KEY.test(entry.versionedKey)) found.push(`installer versionedKey must be <app>/installers/<os>/versions/<version>/<file>, got: ${entry.versionedKey}`);
          }
        }
        for (const entry of updaters) {
          if (typeof entry.key !== "string") continue;
          if (!CURRENT_UPDATER_KEY.test(entry.key)) found.push(`updater key must target the replaceable current R2 object, got: ${entry.key}`);
          if (!patchTier) continue;
          const patchKey = entry.patchKey ? entry.patchKey : entry.key.includes("/updates/") ? entry.key.replace("/updates/", "/installers/") : null;
          if (patchKey === null) found.push(`patch updater key must be convertible to installers/current, got: ${entry.key}`);
          else if (!CURRENT_INSTALLER_KEY.test(patchKey)) found.push(`installer key must target the replaceable current R2 object, got: ${patchKey}`);
        }
      }
      const listed = declared.map((entry) => path.posix.normalize(String(typeof entry === "string" ? entry : entry?.file).replaceAll("\\", "/")));
      if (platform === "android") {
        let aab = null;
        try { aab = validateAndroidTarget(target, { root: ctx.root }).aab?.file ?? null; } catch {  }
        if (aab && !listed.includes(path.posix.normalize(aab.replaceAll("\\", "/")))) found.push("android seal requires targets.android.artifacts to list aab.file");
      }
      if (platform === "ios") {
        const ipa = target.recipe?.spec?.ipa;
        if (typeof ipa === "string" && !listed.includes(path.posix.normalize(ipa.replaceAll("\\", "/")))) found.push("ios seal requires targets.ios.artifacts to list iosPackage.ipa");
      }
      return found;
    },
  },
  {
    id: "updater-placeholder",
    tier: "files",
    needsTarget: false,
    run(ctx) {
      if (ctx.platform !== "win" && ctx.platform !== "mac") return { na: "only the win and mac updaters carry a minisign key" };
      const found = [];
      const where = [];
      const keys = [
        ["release config distribution.updaterPublicKey", ctx.config?.distribution?.updaterPublicKey],
        ["release config distribution.updaterPubkey", ctx.config?.distribution?.updaterPubkey],
        ["target.updater.pubkey", ctx.target?.updater?.pubkey],
        ["target.updater.publicKey", ctx.target?.updater?.publicKey],
      ];
      const endpoints = [];
      for (const dir of new Set([ctx.root, workdirOf(ctx)])) {
        const confPath = path.join(dir, "src-tauri", "tauri.conf.json");
        if (!ctx.exists(confPath)) continue;
        let updater;
        try { updater = JSON.parse(ctx.fs.readFileSync(confPath, "utf8"))?.plugins?.updater; } catch { continue; }
        const label = path.relative(ctx.root, confPath).replaceAll("\\", "/") || "src-tauri/tauri.conf.json";
        keys.push([`${label} plugins.updater.pubkey`, updater?.pubkey]);
        for (const endpoint of asList(updater?.endpoints)) endpoints.push([`${label} plugins.updater.endpoints`, endpoint]);
        where.push(label);
      }
      for (const [label, value] of keys) {
        if (typeof value === "string" && /PLACEHOLDER-/i.test(value)) found.push(`${label} is the placeholder ${JSON.stringify(value.length > 60 ? `${value.slice(0, 60)}...` : value)}: copy the suite updater public key from a shipped app (${where[0] ?? "src-tauri/tauri.conf.json"} plugins.updater.pubkey), or take the app's own key, before any release`);
      }
      for (const [label, value] of endpoints) {
        if (typeof value !== "string") continue;
        let host = "";
        try { host = new URL(value.replace(/\{\{[^}]*\}\}/g, "x")).hostname; } catch { host = ""; }
        if (/\.invalid$/i.test(host)) found.push(`${label} names ${value}, a reserved .invalid host that never resolves: set the real update endpoint before any release`);
      }
      return found;
    },
  },
  {
    id: "distribution-provider",
    tier: "files",
    needsTarget: false,
    run({ config, platform }) {
      if (platform !== "win" && platform !== "mac") return { na: "publish-update.mjs uploads win and mac releases; other platforms upload through their own lane" };
      const distribution = config.distribution;
      const provider = distribution?.provider;
      if (!DISTRIBUTION_PROVIDERS.includes(provider)) return [`release config distribution.provider must be ${DISTRIBUTION_PROVIDERS.join(" or ")}${provider === undefined ? "" : ` (got ${JSON.stringify(provider)})`}`];
      if (provider === "github-releases") {
        try { assertGitHubRepository(distribution.repository); } catch (error) { return [error.message]; }
      }
      return undefined;
    },
  },
  {
    id: "frontend-config-readable",
    tier: "files",
    run(ctx) {
      if (Array.isArray(ctx.target.webBundleScan)) return { na: "target.webBundleScan names the bundle directories" };
      const confPath = path.join(ctx.root, "src-tauri", "tauri.conf.json");
      if (!ctx.exists(confPath)) return { na: "no src-tauri/tauri.conf.json" };
      try { JSON.parse(ctx.fs.readFileSync(confPath, "utf8")); } catch (error) {
        return [`src-tauri/tauri.conf.json is unreadable, so the frontend bundle cannot be located for the mock scan: ${error.message}`];
      }
      return undefined;
    },
  },
  {
    id: "declared-checks-exist",
    tier: "files",
    needsTarget: false,
    run(ctx) {
      const checks = asList(ctx.config.checks).filter((script) => script !== false);
      if (checks.length === 0) return { na: "the config declares no checks" };
      if (ctx.skipChecks) return { na: "the build was asked to skip the declared checks" };
      const file = path.join(workdirOf(ctx), "package.json");
      let scripts;
      try { scripts = JSON.parse(ctx.fs.readFileSync(file, "utf8")).scripts ?? {}; } catch {
        return [`config.checks declares ${checks.map((script) => JSON.stringify(script)).join(", ")} but ${file} is missing or unreadable`];
      }
      return checks.filter((script) => typeof script !== "string" || !Object.hasOwn(scripts, script))
        .map((script) => `config.checks names ${JSON.stringify(script)}, which is not a script in ${path.relative(ctx.root, file).replaceAll("\\", "/") || "package.json"}`);
    },
  },
  {
    id: "sidecar-app-entry",
    tier: "files",
    run(ctx) {
      if (ctx.platform !== "mac" || (ctx.target.mediaSidecar === undefined && ctx.target.externalBin === undefined)) return { na: "no mac sidecar" };
      const hasApp = asList(ctx.target.sign?.prePackageFiles).some((entry) => /\.app\/?$/.test(typeof entry === "string" ? entry : String(entry?.file ?? "")));
      if (hasApp) return undefined;
      return [ctx.target.mediaSidecar !== undefined
        ? "mediaSidecar on macOS needs an .app entry in sign.prePackageFiles"
        : "externalBin on macOS needs an .app entry in sign.prePackageFiles"];
    },
  },
  // What a build, a signature or the release scan refuses later and committed files already show.
  {
    id: "legal-documents",
    tier: "files",
    needsTarget: false,
    run(ctx) {
      if (!ctx.config.legal) return { na: "the config declares no legal documents" };
      const found = [];
      try { assertLegalReleaseContract(ctx.root, ctx.config.legal, app(ctx), ctx.platform); } catch (error) { found.push(error.message); }
      const manifest = path.resolve(ctx.root, String(ctx.config.legal.manifest ?? ""));
      if (!ctx.exists(manifest)) return found;
      const actual = createHash("sha256").update(ctx.fs.readFileSync(manifest)).digest("hex");
      for (const file of rustSources(ctx, path.join(ctx.root, "src-tauri", "src"))) {
        const compiled = /\bLEGAL_MANIFEST_SHA256\s*:\s*&(?:'static\s+)?str\s*=\s*"([0-9a-fA-F]{64})"/.exec(ctx.fs.readFileSync(file, "utf8"))?.[1];
        if (compiled && compiled.toLowerCase() !== actual) found.push(`${path.relative(ctx.root, file).replaceAll("\\", "/")} compiles LEGAL_MANIFEST_SHA256 ${compiled}, but ${ctx.config.legal.manifest} is ${actual}: the app would refuse its own licence`);
      }
      return found;
    },
  },
  {
    id: "window-permissions",
    tier: "files",
    needsTarget: false,
    run(ctx) {
      if (ctx.config.devtools === "content-only") return { na: "the config allows content DevTools" };
      const dir = path.join(ctx.root, "src-tauri", "capabilities");
      if (!ctx.exists(dir)) return { na: "no src-tauri/capabilities" };
      return ctx.fs.readdirSync(dir).filter((name) => /\.(?:json|toml)$/.test(name)).flatMap((name) => {
        const text = ctx.fs.readFileSync(path.join(dir, name), "utf8");
        return ["core:default", "core:webview:default"].filter((grant) => text.includes(`"${grant}"`))
          .map((grant) => `src-tauri/capabilities/${name} grants ${grant}, which includes Tauri's devtools command; the release scan refuses it: list only the core permissions the window uses`);
      });
    },
  },
  {
    id: "bundled-files",
    tier: "files",
    needsTarget: false,
    run(ctx) {
      const file = path.join(ctx.root, "src-tauri", "tauri.conf.json");
      if (!ctx.exists(file)) return { na: "no src-tauri/tauri.conf.json" };
      let resources;
      try { resources = JSON.parse(ctx.fs.readFileSync(file, "utf8")).bundle?.resources; } catch { return { skipped: "an unreadable tauri.conf.json is reported by frontend-config-readable" }; }
      if (!resources || typeof resources !== "object" || Array.isArray(resources)) return undefined;
      const found = [];
      const taken = new Map();
      for (const [from, to] of Object.entries(resources)) {
        const glob = /[*?[]/.test(from);
        const isFile = !glob && ctx.exists(path.resolve(ctx.root, "src-tauri", from)) && !ctx.fs.readdirSync(path.dirname(path.resolve(ctx.root, "src-tauri", from)), { withFileTypes: true }).some((e) => e.name === path.basename(from) && e.isDirectory());
        if (isFile && /[\\/]$/.test(to)) found.push(`src-tauri/tauri.conf.json bundles the file ${from} as ${JSON.stringify(to)}: Tauri takes that as the file's name, not as a folder; end it with the file's own name`);
        else if (!glob && taken.has(to)) found.push(`src-tauri/tauri.conf.json bundles ${taken.get(to)} and ${from} as the same ${JSON.stringify(to)}: the last one replaces the other`);
        taken.set(to, from);
      }
      return found;
    },
  },
  {
    // Refused by the stage-sidecar step only after the compile before it (playright, #2087).
    id: "declared-sidecars",
    tier: "files",
    needsTarget: true,
    run(ctx) {
      const manifest = ctx.config.sidecars;
      if (!manifest || Array.isArray(manifest)) return { na: "no sidecars block" };
      const triples = ctx.platform === "mac" ? [ctx.target.macPackage?.triple ?? "aarch64-apple-darwin"] : [ctx.target.winPackage?.triple ?? "x86_64-pc-windows-msvc"];
      const found = [];
      for (const triple of triples) {
        let staged;
        try { staged = planSidecarStaging({ manifest, target: triple }).entries.filter((e) => !e.skipped).flatMap((e) => e.outputs ?? []); }
        catch (error) { found.push(`sidecars: ${error.message}`); continue; }
        const names = new Set([...staged.map((f) => path.posix.basename(f).replace(/\.exe$/, "").replace(`-${triple}`, "")), ...(ctx.target.externalBin?.names ?? [])]);
        for (const conf of ["tauri.conf.json", ctx.platform === "mac" ? "tauri.macos.conf.json" : "tauri.windows.conf.json"]) {
          const file = path.join(ctx.root, "src-tauri", conf);
          let bins = [];
          try { if (ctx.exists(file)) bins = JSON.parse(ctx.fs.readFileSync(file, "utf8")).bundle?.externalBin ?? []; } catch { continue; }
          for (const bin of bins) if (!names.has(path.posix.basename(bin)) && !ctx.exists(path.join(ctx.root, "src-tauri", `${bin}-${triple}${ctx.platform === "win" ? ".exe" : ""}`))) found.push(`src-tauri/${conf} bundles ${bin}, which no sidecar of the release config puts in place`);
        }
      }
      return found;
    },
  },
  {
    id: "switch-names-in-source",
    tier: "files",
    needsTarget: false,
    run(ctx) {
      const names = [...denyNamesFor().keys()];
      return rustSources(ctx, path.join(ctx.root, "src-tauri", "src")).flatMap((file) => {
        const text = ctx.fs.readFileSync(file, "utf8");
        // Code a release leaves out (tests, debug builds, a feature) is judged in the linked program only.
        if (/#!?\[cfg\((?:[^\]]*\b)?(?:test|debug_assertions|feature)\b/.test(text)) return [];
        const code = text.replace(/^\s*\/\/.*$/gm, "");
        return names.filter((name) => code.includes(`"${name}"`)).map((name) => `${path.relative(ctx.root, file).replaceAll("\\", "/")} holds the switch name "${name}", which no release program may contain`);
      });
    },
  },
  {
    id: "tauri-runtime-patched",
    tier: "files",
    after: ["build-inputs"],
    run(ctx) {
      const lock = ctx.buildInputs().value?.nativeLayout?.lockPath;
      if (!lock || !ctx.exists(lock)) return { na: "no native Cargo.lock" };
      const entry = /\[\[package\]\]\r?\nname = "tauri-runtime-wry"\r?\nversion = "([^"]+)"\r?\nsource = "(registry\+[^"]+)"/.exec(ctx.fs.readFileSync(lock, "utf8"));
      if (!entry) return undefined;
      return [`${path.relative(ctx.root, lock).replaceAll("\\", "/")} locks the unpatched tauri-runtime-wry ${entry[1]}, which reads TAURI_WEBVIEW_AUTOMATION in a release build; the release scan refuses it: patch it to rightkit's trw tag under [patch.crates-io]`];
    },
  },
  {
    id: "media-sidecar-plan",
    tier: "files",
    after: ["build-inputs"],
    run(ctx) {
      if (ctx.target.mediaSidecar === undefined || (ctx.platform !== "mac" && ctx.platform !== "win")) return { na: "the target declares no mediaSidecar" };
      let sidecar;
      try { sidecar = validateMediaSidecarConfig(ctx.target.mediaSidecar, { platform: ctx.platform }); } catch { return { skipped: "an invalid mediaSidecar configuration is reported by the media-sidecar rule" }; }
      const inputs = ctx.buildInputs();
      if (!inputs.ok) return { skipped: "build-inputs is reported on its own" };
      const layout = inputs.value.nativeLayout;
      if (!layout) return [`${app(ctx)} ${ctx.platform} mediaSidecar needs a native Cargo manifest to read the sidecar catalog, and this app has none`];
      if (!sidecar.catalog) return { skipped: "the catalog is resolved through cargo metadata, which the media-sidecar-catalog host row asks" };
      try {
        const loaded = loadSidecarCatalog({ config: sidecar, root: ctx.root, manifestPath: layout.manifestPath, read: (file) => ctx.fs.readFileSync(file) });
        planMediaSidecar({ config: sidecar, ...loaded, root: ctx.root });
      } catch (error) { return [`${app(ctx)} ${ctx.platform} mediaSidecar: [${error.code ?? "ERROR"}] ${error.message}`]; }
      return undefined;
    },
  },
  {
    id: "pre-seal-command",
    tier: "files",
    run(ctx) {
      if (!ctx.target.preSeal) return { na: "no preSeal check" };
      return typeof ctx.target.preSeal.cmd === "string" && ctx.target.preSeal.cmd.trim() ? undefined : ["release preSeal check must declare a command"];
    },
  },
]);

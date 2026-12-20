import path from "node:path";
import { assertArtifactUnchanged, PublicationError } from "./publication-artifacts.mjs";
import { assertUpdaterPlatform } from "./github-updater-release.mjs";
import { RIGHT_SUITE_GATED_ARTIFACT_HOST, RIGHT_SUITE_PUBLIC_INSTALLER_BASE } from "./suite-api.generated.mjs";

const invalid = (why) => { throw new PublicationError("PUBLICATION_ROUTE_INVALID", why); };
const assignment = (route) => JSON.stringify([route.role, route.bucket, route.key, route.name, route.platform, route.signature, route.versionedKey]);

export function sealedArtifactRoutes({ target, config, sourceNames, resolveArtifactPath }) {
  const routes = { patch: [], update: [] };
  for (const artifact of target.installer?.artifacts ?? []) {
    const source = resolveArtifactPath(artifact.file);
    routes.patch.push({ role: "installer", name: sourceNames.get(source), bucket: "public", key: artifact.key, ...(artifact.versionedKey !== undefined ? { versionedKey: artifact.versionedKey } : {}) });
  }
  for (const artifact of target.updater?.artifacts ?? []) {
    const source = resolveArtifactPath(artifact.file);
    const signatureSource = target.updater?.kind === "appinstaller" ? null : resolveArtifactPath(artifact.signature);
    const githubUpdater = config.distribution?.provider === "github-releases";
    const routeKey = artifact.key ?? (githubUpdater ? path.basename(artifact.file) : undefined);
    const patchKey = artifact.patchKey ?? routeKey.replace("/updates/", "/installers/");
    routes.patch.push({ role: "updater", name: sourceNames.get(source), signature: signatureSource ? sourceNames.get(signatureSource) : undefined, bucket: "public", key: patchKey, platform: artifact.platform });
    routes.update.push({ role: "updater", name: sourceNames.get(source), signature: signatureSource ? sourceNames.get(signatureSource) : undefined, bucket: "private", key: routeKey, platform: artifact.platform });
  }
  return routes;
}

// Check the complete multiset. A universal Mac updater uses the same object for
// two platform names. A Windows installer can be its own patch updater.
export function desktopRoutes({ config, platform, tier, manifest }) {
  const target = config.targets?.[platform];
  const artifacts = target?.updater?.artifacts ?? [];
  const installers = target?.installer?.artifacts ?? [];
  const github = config.distribution.provider === "github-releases";
  const patch = !github && tier === "patch";
  const bucket = patch ? "public" : "private";
  const declared = [];
  if (patch) {
    if (!installers.length) invalid("a patch requires at least one installer");
    for (const item of installers) declared.push({ role: "installer", bucket, key: item.key, name: path.basename(item.file), versionedKey: item.versionedKey });
  }
  const targets = new Set();
  for (const item of artifacts) {
    const key = github ? item.key ?? path.basename(item.file) : item.key;
    const platformName = assertUpdaterPlatform(item.platform);
    if (!platformName.startsWith(platform === "mac" ? "darwin-" : "windows-") || targets.has(platformName)) invalid("wrong or duplicate updater platform: " + platformName);
    targets.add(platformName);
    if (typeof key !== "string" || !key) invalid("missing updater key");
    const signature = target.updater.kind === "appinstaller" ? undefined : path.basename(item.signature);
    declared.push({ role: "updater", bucket, name: path.basename(item.file), signature, platform: platformName,
      key: patch ? item.patchKey ?? key.replace("/updates/", "/installers/") : key });
  }
  const routes = manifest.routes?.[patch ? "patch" : "update"];
  if (!declared.length || !Array.isArray(routes) || JSON.stringify(routes.map(assignment).sort()) !== JSON.stringify(declared.map(assignment).sort())) {
    invalid("sealed routes differ from the selected config, tier or platform");
  }
  for (const route of declared) {
    const file = manifest.files.find((f) => f.name === route.name);
    if (!file?.role?.split("+").includes(route.role)) invalid("sealed file has the wrong role: " + route.name);
    if (route.signature && !manifest.files.some((f) => f.name === route.signature && f.role.split("+").includes("updater-signature"))) invalid("updater signature is absent from the seal");
  }
  return { artifacts, installers, routes: declared };
}

export function planR2Publication({ config, platform, tier, sealed, routes, signatureFor, pipelineVersion, now = new Date() }) {
  const { app, version } = config;
  if (config.distribution.provider !== "r2-rightapps" || !["patch", "update"].includes(tier) || !["win", "mac"].includes(platform)) invalid("invalid desktop R2 selection");
  if (config.channel && config.channel !== "stable") invalid("the RightSites desktop feed only serves the stable channel");
  if (!/^[a-z0-9][a-z0-9-]*$/.test(app) || !/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) invalid("invalid app or version for R2");
  const patch = tier === "patch";
  const folder = platform === "mac" ? "mac" : "windows";
  const os = platform === "mac" ? "darwin" : "windows";
  const bucket = patch ? "rightapps-downloads" : "rightapps-updates";
  const base = patch ? RIGHT_SUITE_PUBLIC_INSTALLER_BASE : `https://${RIGHT_SUITE_GATED_ARTIFACT_HOST}`;
  const objects = new Map();
  const platforms = {};
  const registrations = new Map();
  const evidence = new Map();
  const prefix = `${app}/${patch ? "installers" : "updates"}/${folder}/`;
  function add(key, artifact, immutable = false) {
    const stem = prefix + (immutable ? `versions/${version}/` : "current/");
    if (typeof key !== "string" || !key.startsWith(stem) || !/^[A-Za-z0-9][A-Za-z0-9._+-]*$/.test(key.slice(stem.length)) || key.includes("..")) invalid("key must belong to the selected app, tier and platform: " + key);
    if (!immutable && /(?:^|[-_.])v?\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?(?=[-_.]|$)/i.test(key.slice(stem.length))) invalid("versioned filename on a current route");
    const previous = objects.get(key);
    const { sha256, sizeBytes } = artifact;
    if (previous && (previous.sha256 !== sha256 || previous.sizeBytes !== sizeBytes)) invalid("two different artifacts claim " + key);
    objects.set(key, { bucket, key, immutable, sha256, sizeBytes, artifact });
  }
  for (const route of routes) {
    const { key, name, role } = route;
    const artifact = sealed.artifacts.get(name);
    if (!artifact) invalid("unsealed artifact " + name);
    assertArtifactUnchanged(artifact);
    const { sha256, sizeBytes } = artifact;
    add(key, artifact);
    if (route.versionedKey !== undefined) add(route.versionedKey, artifact, true);
    let signature = null;
    if (role === "updater") {
      const item = config.targets[platform].updater.artifacts.find((a) => a.platform === route.platform);
      signature = signatureFor(item);
      platforms[route.platform] = { signature, url: `${base}/${key}` };
      const artifactKey = item.artifactKey || key.replaceAll("/", "__");
      const previous = registrations.get(key);
      if (previous && previous.artifactKey !== artifactKey) invalid("conflicting updater identity for " + key);
      registrations.set(key, { artifactKey, path: key, sha256, sizeBytes });
    }
    const identity = role + ":" + key;
    if (evidence.has(identity) && evidence.get(identity).updaterSignature !== signature) invalid("conflicting signatures for " + key);
    evidence.set(identity, { kind: role, r2Key: key, sha256, sizeBytes, updaterSignature: signature });
  }
  if (registrations.size && (config.channel || "stable") !== "stable") invalid("the registration service accepts only the stable channel");
  if (registrations.size && patch && [...evidence.values()].filter((v) => v.kind === "installer").length !== 1) invalid("the patch registration service requires exactly one installer");
  if (registrations.size > 1) invalid("the registration service requires one updater artifact for this platform");
  if (!objects.size || (!patch && !registrations.size)) invalid("no artifacts for the selected tier");
  if (new Set([...registrations.values()].map((r) => r.artifactKey)).size !== registrations.size) invalid("duplicate registration artifact identity");
  const body = registrations.size ? {
    appKey: app, version, channel: config.channel || "stable", platform: os,
    manifest: { version, tier, notes: process.env.RIGHT_RELEASE_NOTES || `${app} ${version}`, pub_date: now.toISOString(), platforms },
    artifacts: [...registrations.values()],
    artifactManifest: { schema: 1, pipelineVersion, appKey: app, appVersion: version, tier, platform: os, artifacts: [...evidence.values()] },
  } : null;
  return { app, version, platform, tier, bucket, objects: [...objects.values()], body, route: patch ? "/v1/admin/apps/patches" : "/v1/admin/apps/releases" };
}

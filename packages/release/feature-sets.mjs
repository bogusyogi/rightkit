export const FEATURE_SET_HOSTS = Object.freeze(["darwin", "win32", "linux"]);

const isPlainObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const where = (crate, key, index) => `ci/gate.config.json rust.${crate}.${key}[${index}]`;

export const isScopedFeatureSet = (entry) => isPlainObject(entry);

export function featureSetEntries(list, key = "featureSets", crate = "<crate>") {
  if (!Array.isArray(list)) throw new Error(`ci/gate.config.json rust.${crate}.${key} must be a list of feature sets, not ${JSON.stringify(list)}`);
  return list.map((entry, index) => {
    if (Array.isArray(entry)) return { features: entry, hosts: null };
    const at = where(crate, key, index);
    if (!isPlainObject(entry)) throw new Error(`${at} must be an argv array or a { features, hosts, hostsReason } object, not ${JSON.stringify(entry)}`);
    const unknown = Object.keys(entry).filter((k) => !["features", "hosts", "hostsReason"].includes(k));
    if (unknown.length) throw new Error(`${at} has unknown key(s) ${unknown.join(", ")}; a host-scoped set is { features, hosts, hostsReason }`);
    if (!Array.isArray(entry.features) || entry.features.some((word) => typeof word !== "string" || !word)) throw new Error(`${at}.features must be an argv array of non-empty strings`);
    const hosts = entry.hosts;
    if (!Array.isArray(hosts) || hosts.length === 0 || hosts.some((host) => !FEATURE_SET_HOSTS.includes(host)) || new Set(hosts).size !== hosts.length) {
      throw new Error(`${at}.hosts must be a non-empty list of distinct hosts from ${FEATURE_SET_HOSTS.join(", ")}, not ${JSON.stringify(hosts)}`);
    }
    if (typeof entry.hostsReason !== "string" || !entry.hostsReason.trim()) throw new Error(`${at} needs a non-empty hostsReason (why the feature set builds on those hosts only)`);
    return { features: entry.features, hosts };
  });
}

const hasScoped = (list) => Array.isArray(list) && list.some((entry) => !Array.isArray(entry));
const needPlatform = (crate, key) => new Error(`ci/gate.config.json rust.${crate}.${key} has host-scoped sets: the host's platform (darwin, win32 or linux) is required to plan them`);

export function hostFeatureSets(entry, platform, key = "featureSets", crate = "<crate>") {
  const list = entry?.[key];
  if (list === undefined || !hasScoped(list)) return list;
  if (!FEATURE_SET_HOSTS.includes(platform)) throw needPlatform(crate, key);
  return featureSetEntries(list, key, crate).filter((set) => set.hosts === null || set.hosts.includes(platform)).map((set) => set.features);
}

export function crossFeatureSets(entry, platform, key = "featureSets", crate = "<crate>") {
  const list = entry?.[key];
  if (list === undefined || !hasScoped(list)) return list;
  if (!FEATURE_SET_HOSTS.includes(platform)) throw needPlatform(crate, key);
  return featureSetEntries(list, key, crate).filter((set) => set.hosts === null).map((set) => set.features);
}

export function allFeatureSets(entry, key = "featureSets", crate = "<crate>") {
  const list = entry?.[key];
  if (list === undefined || !hasScoped(list)) return list;
  return featureSetEntries(list, key, crate).map((set) => set.features);
}

export function hasHostScopedSets(entry, crate = "<crate>") {
  let scoped = false;
  for (const key of ["featureSets", "checkFeatureSets"]) {
    if (entry?.[key] === undefined) continue;
    featureSetEntries(entry[key], key, crate);
    if (hasScoped(entry[key])) scoped = true;
  }
  return scoped;
}

export function unlintedFeatures(entry, crate = "<crate>") {
  const value = entry?.unlintedFeatures;
  if (value === undefined) return {};
  const at = `ci/gate.config.json rust.${crate}.unlintedFeatures`;
  if (!isPlainObject(value) || Object.keys(value).length === 0) throw new Error(`${at} must be an object of { "<feature>": "<reason>" }`);
  for (const [feature, reason] of Object.entries(value)) {
    if (!feature.trim()) throw new Error(`${at} names an empty feature`);
    if (typeof reason !== "string" || !reason.trim()) throw new Error(`${at}.${feature} needs a non-empty reason (why the gate never lints it)`);
  }
  return value;
}

export const defaultCheckFeatureSets = (entry, crate = "<crate>") => (Object.keys(unlintedFeatures(entry, crate)).length ? [] : [["--all-features"]]);

// Shape and upload must recognize the same provider fields. Provider-specific validation stays with each uploader.
export const PLAY_DISTRIBUTION_KEYS = Object.freeze(["provider", "packageName", "track", "releaseStatus", "releaseName", "serviceAccount"]);
export const IOS_DISTRIBUTION_KEYS = Object.freeze(["provider", "appId", "bundleId", "track", "groups", "submitExternalBetaReview", "waitTimeoutSeconds", "pollIntervalSeconds", "credentials", "refusedEnv"]);
export const DESKTOP_DISTRIBUTION_KEYS = Object.freeze(["provider", "repository", "bucket", "updaterKeyId", "updaterPublicKey", "updaterPubkey"]);

export function targetDistribution(config, platform) {
  return config?.targets?.[platform]?.distribution ?? config?.distribution;
}

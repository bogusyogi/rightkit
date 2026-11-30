export function targetDistribution(config, platform) {
  return config?.targets?.[platform]?.distribution ?? config?.distribution;
}

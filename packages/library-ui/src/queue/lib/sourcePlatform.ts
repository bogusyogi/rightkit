import type { Kind } from "../contract.js";

const PLATFORM_DOMAINS = {
  youtube: ["youtube.com", "youtu.be"],
  instagram: ["instagram.com"],
  threads: ["threads.net", "threads.com"],
  tiktok: ["tiktok.com"],
  facebook: ["facebook.com", "fb.watch"],
  soundcloud: ["soundcloud.com"],
  x: ["x.com", "twitter.com"],
  vimeo: ["vimeo.com"],
  twitch: ["twitch.tv"],
  reddit: ["reddit.com", "redd.it"],
  bandcamp: ["bandcamp.com"],
  mixcloud: ["mixcloud.com"],
} as const satisfies Record<string, readonly string[]>;

export type SourcePlatformId = keyof typeof PLATFORM_DOMAINS;

const PLATFORM_IDS = Object.keys(PLATFORM_DOMAINS) as SourcePlatformId[];

/** The platform a source comes from, by its host, else by its kind; the host app names and colours it. */
export function sourcePlatform(kind: Kind, input: string): SourcePlatformId | undefined {
  try {
    const url = new URL(input);
    if (/^https?:$/.test(url.protocol)) {
      const host = url.hostname.toLowerCase();
      const platform = PLATFORM_IDS.find((id) =>
        PLATFORM_DOMAINS[id].some((domain) => host === domain || host.endsWith(`.${domain}`)),
      );
      if (platform) return platform;
    }
  } catch {
    // Local paths and unresolved inputs retain their detected source kind.
  }
  const id = ["reel", "carousel", "instagram_post"].includes(kind) ? "instagram" : kind;
  return PLATFORM_IDS.find((platform) => platform === id);
}

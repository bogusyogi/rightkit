export const PLATFORM_DIRS = Object.freeze({ win: "windows", windows: "windows", mac: "mac", android: "android", ios: "ios" });

export function platformDirOf(platform) {
  if (typeof platform !== "string" || !/^[a-z][a-z0-9-]{0,31}$/.test(platform)) throw new TypeError(`${JSON.stringify(platform ?? null)} is not a platform name`);
  return Object.hasOwn(PLATFORM_DIRS, platform) ? PLATFORM_DIRS[platform] : platform;
}

export const platformOfDir = (dir) => (dir === "windows" ? "win" : dir);

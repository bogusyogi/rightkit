// The engine's paths come in the machine's own form. A backslash separates only in a Windows path: elsewhere it is
// part of a name.

export const isWindowsPath = (path: string): boolean => /^([A-Za-z]:|\\\\)/.test(path);

const lastSeparator = (path: string): number =>
  Math.max(path.lastIndexOf("/"), isWindowsPath(path) ? path.lastIndexOf("\\") : -1);

export const baseName = (path: string): string => path.slice(lastSeparator(path) + 1);

/** The folder a path is in; a drive or the top folder is its own parent. */
export function parentPath(path: string): string {
  const at = lastSeparator(path);
  if (at < 0) return path;
  const parent = path.slice(0, at);
  if (parent === "") return path.slice(0, 1);
  // `\\?\C:` is a drive too.
  return /^(\\\\\?\\)?[A-Za-z]:$/.test(parent) ? path.slice(0, at + 1) : parent;
}

/** A Windows path without its long-path prefix: `\\?\C:\a` is `C:\a`, `\\?\UNC\server\share` is `\\server\share`. */
export const plainPath = (path: string): string => path.replace(/^\\\\\?\\UNC\\/, "\\\\").replace(/^\\\\\?\\/, "");

const minted = new WeakSet();

export function brandReleaseSource(source) {
  minted.add(source);
  return source;
}

export function isReleaseSource(source) {
  return typeof source === "object" && source !== null && minted.has(source);
}

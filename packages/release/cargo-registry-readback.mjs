import { setTimeout as sleep } from "node:timers/promises";
import { PublicationError } from "./publication-artifacts.mjs";

export function cargoIndexUrl(name) {
  if (!/^[a-z0-9_-]+$/i.test(name)) throw new Error(`invalid crate name: ${name}`);
  const lower = name.toLowerCase();
  const prefix = lower.length === 1 ? "1" : lower.length === 2 ? "2"
    : lower.length === 3 ? `3/${lower[0]}` : `${lower.slice(0, 2)}/${lower.slice(2, 4)}`;
  return `https://index.crates.io/${prefix}/${lower}`;
}

/** The highest stable, unyanked version in a crate's index file; null when it has none. */
export function newestStable(indexText) {
  const stable = indexText.split(/\r?\n/).filter((line) => line.trim()).map((line) => JSON.parse(line))
    .filter((record) => !record.yanked && /^\d+\.\d+\.\d+(\+|$)/.test(record.vers)).map((record) => record.vers);
  const parts = (version) => version.split("+")[0].split(".").map(Number);
  return stable.sort((a, b) => { const [x, y] = [parts(a), parts(b)]; return x[0] - y[0] || x[1] - y[1] || x[2] - y[2]; }).at(-1) ?? null;
}

/** Reads the index CDN, not crates.io/api: the API answers 429 when every crate is asked in one run. */
export async function cargoIndexLatest(name, fetchImpl = fetch) {
  const url = cargoIndexUrl(name);
  const response = await fetchImpl(url, { headers: { accept: "text/plain", "user-agent": "rightkit-release" }, signal: AbortSignal.timeout(15_000) });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
  return newestStable(await response.text());
}

export async function verifyCargoRegistry({ name, version, sha256 }, deps = {}) {
  const fetchImpl = deps.fetch ?? fetch;
  const wait = deps.sleep ?? sleep;
  const now = deps.now ?? (() => performance.now());
  const timeoutMs = deps.timeoutMs ?? 300_000;
  const deadline = now() + timeoutMs;
  const url = cargoIndexUrl(name);
  let delayMs = 1_000;
  while (now() < deadline) {
    let entry;
    try {
      const response = await fetchImpl(url, {
        headers: { Accept: "text/plain", "Cache-Control": "no-cache", "User-Agent": "rightkit-release" },
        signal: AbortSignal.timeout(Math.max(1, Math.ceil(Math.min(30_000, deadline - now())))), redirect: "error",
      });
      if (response.ok) {
        entry = (await response.text()).split(/\r?\n/).filter((line) => line.trim())
          .map((line) => JSON.parse(line)).find((record) => record.name === name && record.vers === version);
      }
    } catch {
    }
    if (entry) {
      if (entry.cksum !== sha256) {
        const error = new PublicationError("PUBLICATION_REGISTRY_MISMATCH",
          `${name}@${version}: verified sha256 ${sha256}, registry sha256 ${entry.cksum ?? "<missing>"}. Operator must yank this version with cargo yank --vers ${version} ${name}; no automatic yank was performed.`);
        error.expectedSha256 = sha256;
        error.registrySha256 = entry.cksum;
        throw error;
      }
      return { name, version, sha256 };
    }
    const remainingMs = deadline - now();
    if (remainingMs <= 0) break;
    await wait(Math.min(delayMs, remainingMs));
    delayMs = Math.min(delayMs * 2, 15_000);
  }
  throw new PublicationError("PUBLICATION_REGISTRY_TIMEOUT", `${name}@${version} checksum was not visible at ${url} within ${timeoutMs}ms`);
}

/** What a crate's index file says about one version: "live", "yanked" or "missing". Reads the file the index serves, nothing else. */
export function cargoIndexVersionState(indexText, version) {
  let state = "missing";
  for (const line of String(indexText).split(/\r?\n/)) {
    if (!line.trim()) continue;
    let record;
    try { record = JSON.parse(line); } catch { continue; }
    if (record.vers !== version) continue;
    if (!record.yanked) return "live";
    state = "yanked";
  }
  return state;
}

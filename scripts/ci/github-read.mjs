// One GET of the GitHub API for the publishing proofs. GitHub's hourly limit of requests for a token answers 429, or 403 with no requests
// left. The limit is waited out once when its reset is within fifteen minutes; a longer wait is refused with the reset time.
const WAIT_LIMIT_MS = 15 * 60_000;
const MARGIN_MS = 1000;

/** The reset time of the limit in India Standard Time, as HH:MM IST. */
export function resetTime(epochSeconds) {
  const clock = new Date(epochSeconds * 1000).toLocaleTimeString("en-GB", { timeZone: "Asia/Kolkata", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  return `${clock} IST`;
}

function isLimited(response) {
  if (response.status === 429) return true;
  return response.status === 403 && response.headers?.get?.("x-ratelimit-remaining") === "0";
}

/**
 * The JSON of one route. A limit is waited out once, when the reset is within WAIT_LIMIT_MS; the wait is written by `log`. A limit that
 * is not waited out, or that is still there after the wait, is refused with "GitHub's hourly limit, resets at HH:MM IST".
 */
export async function githubGet(api, token, route, fetchImpl, { sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), now = Date.now, log = (text) => process.stderr.write(text) } = {}) {
  const request = () => fetchImpl(`${api}${route}`, {
    headers: { accept: "application/vnd.github+json", authorization: `Bearer ${token}`, "x-github-api-version": "2022-11-28" },
    signal: AbortSignal.timeout(30_000),
  });
  let response = await request();
  if (isLimited(response)) {
    const reset = Number(response.headers?.get?.("x-ratelimit-reset"));
    if (!Number.isFinite(reset) || reset <= 0) throw new Error("GitHub's hourly limit is reached; GitHub gives no time of the reset");
    const at = resetTime(reset);
    const wait = reset * 1000 - now();
    if (wait > WAIT_LIMIT_MS) throw new Error(`GitHub's hourly limit, resets at ${at}: the wait is longer than 15 minutes, so the proof is refused`);
    log(`GitHub's hourly limit, resets at ${at}: waiting ${Math.ceil(Math.max(0, wait) / 60_000)} minute(s), once\n`);
    await sleep(Math.max(0, wait) + MARGIN_MS);
    response = await request();
    if (isLimited(response)) throw new Error(`GitHub's hourly limit, resets at ${at}: still limited after the one wait`);
  }
  if (!response.ok) throw new Error(`GitHub ${route.split("?")[0]} answered HTTP ${response.status}`);
  return response.json();
}

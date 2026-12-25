// The GitHub reads of the publishing proofs: GitHub's hourly limit is waited out once when its reset is within fifteen minutes, and a longer
// limit or a limit still there after the wait is refused with its reset time. Each test uses a fake fetch and a fake clock.
import assert from "node:assert/strict";
import test from "node:test";
import { githubGet, resetTime } from "./github-read.mjs";

const NOW = Date.UTC(2026, 11, 26, 4, 40, 0);
const epoch = (ms) => Math.floor(ms / 1000);

function reply(status, body = {}, headers = {}) {
  const map = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k.toLowerCase(), String(v)]));
  return { ok: status >= 200 && status < 300, status, headers: { get: (key) => map[key.toLowerCase()] ?? null }, json: async () => body };
}

function fakes(replies) {
  const calls = [];
  const sleeps = [];
  const logs = [];
  const fetchImpl = async (url) => {
    calls.push(url);
    const next = replies.shift();
    assert.ok(next, "no more replies were prepared");
    return next;
  };
  return {
    calls,
    sleeps,
    logs,
    options: {
      now: () => NOW,
      sleep: async (ms) => { sleeps.push(ms); },
      log: (text) => { logs.push(text); },
    },
    fetchImpl,
  };
}

test("a success is read as its JSON, with no wait and no log", async () => {
  const f = fakes([reply(200, { id: 7 })]);
  assert.deepEqual(await githubGet("https://api.example", "t", "/x", f.fetchImpl, f.options), { id: 7 });
  assert.equal(f.sleeps.length, 0);
  assert.equal(f.logs.length, 0);
});

test("a limit (429) that resets within fifteen minutes is waited out once, then read", async () => {
  const f = fakes([reply(429, {}, { "x-ratelimit-reset": epoch(NOW + 10 * 60_000) }), reply(200, { id: 8 })]);
  assert.deepEqual(await githubGet("https://api.example", "t", "/x", f.fetchImpl, f.options), { id: 8 });
  assert.equal(f.calls.length, 2, "one retry, not a loop");
  assert.equal(f.sleeps.length, 1);
  assert.ok(f.sleeps[0] >= 10 * 60_000, "the wait reaches the reset");
  assert.equal(f.logs.length, 1);
  assert.match(f.logs[0], /GitHub's hourly limit, resets at \d\d:\d\d IST: waiting 10 minute\(s\), once/);
});

test("a 403 with no requests left is the same limit, and the wait is taken", async () => {
  const f = fakes([reply(403, {}, { "x-ratelimit-remaining": "0", "x-ratelimit-reset": epoch(NOW + 60_000) }), reply(200, { ok: true })]);
  assert.deepEqual(await githubGet("https://api.example", "t", "/x", f.fetchImpl, f.options), { ok: true });
  assert.equal(f.sleeps.length, 1);
});

test("a limit that resets after fifteen minutes is refused with its reset time, with no wait", async () => {
  const reset = epoch(NOW + 30 * 60_000);
  const f = fakes([reply(429, {}, { "x-ratelimit-reset": reset })]);
  await assert.rejects(githubGet("https://api.example", "t", "/x", f.fetchImpl, f.options), (error) => {
    return error.message === `GitHub's hourly limit, resets at ${resetTime(reset)}: the wait is longer than 15 minutes, so the proof is refused`;
  });
  assert.equal(f.calls.length, 1);
  assert.equal(f.sleeps.length, 0);
});

test("a limit still there after the one wait is refused, and it is not waited out a second time", async () => {
  const f = fakes([reply(429, {}, { "x-ratelimit-reset": epoch(NOW + 60_000) }), reply(429, {}, { "x-ratelimit-reset": epoch(NOW + 60_000) })]);
  await assert.rejects(githubGet("https://api.example", "t", "/x", f.fetchImpl, f.options), /still limited after the one wait/);
  assert.equal(f.calls.length, 2);
  assert.equal(f.sleeps.length, 1);
});

test("a limit with no reset time is refused as such, not waited out", async () => {
  const f = fakes([reply(429, {})]);
  await assert.rejects(githubGet("https://api.example", "t", "/x", f.fetchImpl, f.options), /gives no time of the reset/);
  assert.equal(f.sleeps.length, 0);
});

test("a 403 that is not a limit, and any other error, are not waited out and name the status", async () => {
  const forbidden = fakes([reply(403, {}, { "x-ratelimit-remaining": "42" })]);
  await assert.rejects(githubGet("https://api.example", "t", "/x", forbidden.fetchImpl, forbidden.options), /answered HTTP 403/);
  const broken = fakes([reply(500)]);
  await assert.rejects(githubGet("https://api.example", "t", "/x", broken.fetchImpl, broken.options), /answered HTTP 500/);
  assert.equal(forbidden.sleeps.length + broken.sleeps.length, 0);
});

test("the time of a reset is written as HH:MM IST", () => {
  assert.match(resetTime(epoch(NOW)), /^\d\d:\d\d IST$/);
  assert.equal(resetTime(epoch(Date.UTC(2026, 11, 26, 4, 40, 0))), "10:10 IST");
});

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { hostAppName, hostProducerApps, setHostAppName, setHostProducerApps } from "../dist/appName.js";
import {
  accountOrdinals,
  awaitingDecision,
  charCount,
  isApproved,
  jobsByAccount,
  mediaReady,
  shortHash,
} from "../dist/data/derive.js";
import { disclosureFound, firstSentence } from "../dist/data/draftRules.js";
import { EngineReadError } from "../dist/data/engine/errors.js";
import {
  accountId,
  accountKey,
  accountOf,
  allowanceOf,
  draftKey,
  encodeRejection,
  jobKey,
  parseAccountId,
  parseDraftKey,
  parseJobKey,
  parseRejection,
  parseScopeKey,
  publishFailureOf,
  publishProgressFor,
  rowOf,
  spendReportOf,
} from "../dist/data/engine/mapping.js";
import { MockDataSource } from "../dist/data/mock/mockDataSource.js";
import { formatMicro, formatMilli, groupDigits, monthOfInstant } from "../dist/data/money.js";
import { DRAFT_ONLY_PLATFORMS, SOCIAL_PLATFORMS, isKnownPlatform, isSocialPlatform } from "../dist/data/platforms.js";
import {
  dateKeyAdd,
  dateKeyInZone,
  daysUntil,
  mondayOf,
  remaining,
  timeInZone,
  weekDays,
  weekdayIndex,
  zoneOffset,
} from "../dist/data/time.js";
import {
  DISPATCH_OUTCOME_LABEL,
  inboxKindText,
  inboxStateText,
  outcomeUnknownExplanation,
  platformName,
} from "../dist/screens/labels.js";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PACKAGE_JSON = JSON.parse(fs.readFileSync(path.join(PACKAGE_ROOT, "package.json"), "utf8"));

const SAMPLE_SCOPE = { venture: "v/1", channel: "ch%2", account: "acct main" };

function basePublishJob(overrides = {}) {
  return {
    job_id: "job-1",
    scope: { venture: "v1", channel: "c1", account: "a1" },
    remote_account: "rem-1",
    platform: "instagram",
    entry_id: "entry-1",
    entry_revision: 2,
    payload: { caption: "hi", format: "reel" },
    phase: "create",
    remote: { container_id: null, post_id: null, permalink: null },
    attempts: 3,
    polls: 0,
    reconciles: 0,
    inflight: null,
    next_attempt_at: null,
    state: "failed",
    last_error_code: "retries_exhausted",
    last_error_message: null,
    created_at: "2026-10-12T10:00:00Z",
    updated_at: "2026-10-12T10:05:00Z",
    revision: 1,
    resolution: null,
    ...overrides,
  };
}

test("host app name and producer apps are read dynamically after module load (0.2.0 & 0.2.1 regression)", async () => {
  const prevApp = hostAppName();
  const prevProducers = hostProducerApps();
  try {
    setHostAppName("PostRight");
    setHostProducerApps("GenRight or CutRight");

    assert.equal(hostAppName(), "PostRight");
    assert.equal(hostProducerApps(), "GenRight or CutRight");
    assert.match(outcomeUnknownExplanation(), /PostRight will not retry/);
    assert.match(
      publishFailureOf(basePublishJob({ last_error_code: "retries_exhausted" })).summary,
      /so PostRight stopped\./,
    );
    assert.equal(
      DISPATCH_OUTCOME_LABEL.awaiting_approval.text,
      "Waiting for approval in the producer's app (GenRight or CutRight): approve the assets there, then run the brief again",
    );

    // Regression 0.2.1: mock fixtures read hostAppName() lazily instead of capturing "App" at load time.
    const mock = new MockDataSource({ latencyMs: 0 });
    const drafts = await mock.listDrafts();
    const redditDraft = drafts.find((d) => d.id === "mock-draft-reddit-comment-001");
    assert.ok(redditDraft?.body.includes("PostRight"), `draft body should name PostRight: ${redditDraft?.body}`);

    const unmatchedInbox = await mock.listInbox(null);
    const unmatchedComment = unmatchedInbox.rows.find((r) => r.readable && r.eventId === "inbox-fixture-0005");
    assert.ok(unmatchedComment?.readable && unmatchedComment.text?.includes("PostRight"));

    const scopes = await mock.listScopes();
    const publishJobs = await mock.listPublishJobs(scopes[0].id);
    const rateLimited = publishJobs.find((j) => j.jobId === "pj-fixture-0002");
    assert.ok(rateLimited?.errorMessage?.includes("PostRight"));

    // Clearing producer apps removes the parenthetical cleanly.
    setHostProducerApps("");
    assert.equal(
      DISPATCH_OUTCOME_LABEL.awaiting_approval.text,
      "Waiting for approval in the producer's app: approve the assets there, then run the brief again",
    );
  } finally {
    setHostAppName(prevApp);
    setHostProducerApps(prevProducers);
  }
});

test("exact decimal money formatting avoids floating-point drift", () => {
  assert.equal(groupDigits("0"), "0");
  assert.equal(groupDigits("18450"), "18,450");
  assert.equal(groupDigits("-1234567"), "-1,234,567");

  assert.equal(formatMicro(0), "0.000000");
  assert.equal(formatMicro(2_500_000), "2.500000");
  assert.equal(formatMicro(-400_000), "-0.400000");
  assert.equal(formatMicro(1_234_567_890_123), "1,234,567.890123");

  assert.equal(formatMilli(0), "0");
  assert.equal(formatMilli(1500), "1.5");
  assert.equal(formatMilli(250), "0.25");
  assert.equal(formatMilli(4000), "4");
  assert.equal(formatMilli(-50), "-0.05");
  assert.equal(formatMilli(1_000_005), "1,000.005");

  assert.equal(monthOfInstant("2026-10-12T18:30:00Z"), "2026-10");
});

test("firstSentence and disclosureFound inspect only the first sentence and ignore blank phrases", () => {
  assert.equal(firstSentence("Hello world. Second sentence."), "Hello world.");
  assert.equal(firstSentence("Line one\nLine two. Still line two."), "Line one");
  assert.equal(firstSentence("Question? Next!"), "Question?");
  assert.equal(firstSentence("No punctuation at all"), "No punctuation at all");

  assert.equal(disclosureFound("Disclosure: I built this tool. More details.", ["disclosure:"]), true);
  assert.equal(disclosureFound("Great tip! Disclosure: I built this.", ["disclosure:"]), false);
  assert.equal(disclosureFound("Any body", ["", "   "]), false);
  assert.equal(disclosureFound("Any body", []), false);
});

test("derive helpers compute per-venture/platform ordinals, code-point lengths and readiness flags", () => {
  const mkAccount = (id, ventureId, platform) => ({ id, venture: { id: ventureId, name: ventureId }, platform });
  const ordinals = accountOrdinals([
    mkAccount("a1", "v1", "instagram"),
    mkAccount("a2", "v1", "instagram"),
    mkAccount("a3", "v1", "x"),
    mkAccount("a4", "v2", "instagram"),
  ]);
  assert.deepEqual(ordinals.get("a1"), { label: "Account A", letter: "A", index: 0, of: 2 });
  assert.deepEqual(ordinals.get("a2"), { label: "Account B", letter: "B", index: 1, of: 2 });
  assert.deepEqual(ordinals.get("a3"), { label: "Account A", letter: "A", index: 0, of: 1 });
  assert.deepEqual(ordinals.get("a4"), { label: "Account A", letter: "A", index: 0, of: 1 });

  assert.equal(shortHash("sha256:abcdef0123456789"), "abcdef01");
  assert.equal(charCount("a🚀b"), 3);

  const pendingJob = { accountId: "a1", approval: { status: "pending" }, mediaItems: [{ status: "ready" }] };
  const approvedEmptyMedia = { accountId: "a1", approval: { status: "approved" }, mediaItems: [] };
  const invalidatedJob = { accountId: "a2", approval: { status: "invalidated" }, mediaItems: [{ status: "ready" }, { status: "missing" }] };
  assert.equal(awaitingDecision(pendingJob), true);
  assert.equal(awaitingDecision(invalidatedJob), true);
  assert.equal(isApproved(approvedEmptyMedia), true);
  assert.equal(mediaReady(pendingJob), true);
  assert.equal(mediaReady(approvedEmptyMedia), false);
  assert.equal(mediaReady(invalidatedJob), false);

  const grouped = jobsByAccount([pendingJob, approvedEmptyMedia, invalidatedJob]);
  assert.equal(grouped.get("a1").length, 2);
  assert.equal(grouped.get("a2").length, 1);
});

test("time helpers handle cross-timezone dates, Monday-indexed weeks and remaining intervals", () => {
  assert.equal(dateKeyInZone("2026-10-13T01:30:00Z", "America/New_York"), "2026-10-12");
  assert.equal(timeInZone("2026-10-13T01:30:00Z", "America/New_York"), "21:30");
  assert.equal(dateKeyInZone("2026-10-13T23:30:00Z", "Asia/Tokyo"), "2026-10-14");
  assert.equal(zoneOffset("2026-10-13T12:00:00Z", "UTC"), "+00:00");
  assert.equal(zoneOffset("2026-10-13T12:00:00Z", "Asia/Tokyo"), "+09:00");

  assert.equal(dateKeyAdd("2026-10-31", 1), "2026-11-01");
  // 2026-10-12 is Monday (0), 2026-10-18 is Sunday (6).
  assert.equal(weekdayIndex("2026-10-12"), 0);
  assert.equal(weekdayIndex("2026-10-18"), 6);
  assert.equal(mondayOf("2026-10-15"), "2026-10-12");
  assert.deepEqual(weekDays("2026-10-12"), [
    "2026-10-12", "2026-10-13", "2026-10-14", "2026-10-15", "2026-10-16", "2026-10-17", "2026-10-18",
  ]);

  assert.equal(remaining("2026-10-12T10:00:00Z", "2026-10-12T10:00:00Z"), "now");
  assert.equal(remaining("2026-10-12T10:15:00Z", "2026-10-12T10:00:00Z"), "15 min");
  assert.equal(remaining("2026-10-12T22:50:00Z", "2026-10-12T11:00:00Z"), "11 h 50 min");
  assert.equal(remaining("2026-10-15T10:00:00Z", "2026-10-12T10:00:00Z"), "3 days");
  assert.equal(daysUntil("2026-10-15", "2026-10-12T12:00:00Z"), 3);
});

test("platforms and labels never drop unknown platforms, kinds or states and resist prototype keys", () => {
  assert.equal(SOCIAL_PLATFORMS.length, 10);
  assert.equal(isSocialPlatform("instagram"), true);
  assert.equal(isSocialPlatform("reddit"), false);
  assert.equal(DRAFT_ONLY_PLATFORMS.includes("reddit"), true);
  assert.equal(isKnownPlatform("reddit"), true);
  assert.equal(isKnownPlatform("unknown_net"), false);

  assert.equal(platformName("youtube"), "YouTube");
  assert.equal(platformName("reddit"), "Reddit");
  assert.equal(platformName("future_net"), "future_net (unknown platform)");

  assert.equal(inboxKindText("comment"), "Comment");
  assert.equal(inboxKindText("toString"), "Kind not shown by the desktop: toString");
  assert.deepEqual(inboxStateText("handled"), { text: "Handled", tone: "ok" });
  assert.deepEqual(inboxStateText("__proto__"), { text: "State not shown by the desktop: __proto__", tone: "bad" });
});

test("engine mapping round-trips encoded keys, enforces safe integers for money and isolates unreadable rows", () => {
  const scopeId = accountKey(SAMPLE_SCOPE);
  assert.deepEqual(parseScopeKey(scopeId), SAMPLE_SCOPE);
  assert.equal(parseScopeKey("a/b"), null);
  assert.equal(parseScopeKey("a/%E0%A4%A/c"), null);

  const jk = jobKey(SAMPLE_SCOPE, "entry/99");
  assert.deepEqual(parseJobKey(jk), { scope: SAMPLE_SCOPE, entryId: "entry/99" });
  assert.equal(parseJobKey("bad"), null);

  const aid = accountId(SAMPLE_SCOPE, "instagram");
  assert.deepEqual(parseAccountId(aid), { scope: SAMPLE_SCOPE, platform: "instagram" });

  const dk = draftKey(SAMPLE_SCOPE, "draft/7");
  assert.deepEqual(parseDraftKey(dk), { scope: SAMPLE_SCOPE, draftId: "draft/7" });

  assert.deepEqual(parseRejection(encodeRejection("timing", "Too early")), { reason: "timing", note: "Too early" });
  assert.deepEqual(parseRejection(encodeRejection("wrong_account", "   ")), { reason: "wrong_account", note: null });

  // publishProgressFor ignores jobs for older entry revisions.
  const entry = { entry_id: "entry-1", revision: 3 };
  assert.equal(publishProgressFor([basePublishJob({ entry_id: "entry-1", entry_revision: 2 })], entry), null);
  assert.equal(publishProgressFor([basePublishJob({ entry_id: "entry-1", entry_revision: 3, state: "waiting", next_attempt_at: "2026-10-12T12:00:00Z" })], entry)?.resumeAtUtc, "2026-10-12T12:00:00Z");

  // publishFailureOf handles terminal failure/unknown/cancelled-with-reason and rejects unknown states.
  assert.equal(publishFailureOf(basePublishJob({ state: "published" })), null);
  assert.equal(publishFailureOf(basePublishJob({ state: "cancelled", last_error_code: null })), null);
  assert.equal(publishFailureOf(basePublishJob({ state: "outcome_unknown" }))?.kind, "outcome_unknown");
  assert.throws(
    () => publishFailureOf(basePublishJob({ state: "mystery_state" })),
    (err) => err instanceof EngineReadError && err.code === "engine_mapping",
  );

  // Money mapping refuses non-safe integers instead of rounding.
  assert.throws(
    () => allowanceOf({
      scope: SAMPLE_SCOPE,
      month: "2026-10",
      currency: "USD",
      limit_micro: 12.5,
      reserved_micro: 0,
      committed_micro: 0,
      remaining_micro: 12,
      revision: 1,
      updated_at: "2026-10-12T00:00:00Z",
    }),
    (err) => err instanceof EngineReadError && err.code === "engine_mapping",
  );
  assert.throws(
    () => spendReportOf({
      scope: SAMPLE_SCOPE,
      month: "2026-10",
      currency: "USD",
      limit_micro: Number.MAX_SAFE_INTEGER + 10,
      reserved_micro: 0,
      committed_micro: 0,
      remaining_micro: 0,
      reconciles: true,
      routes: [],
    }),
    (err) => err instanceof EngineReadError && err.code === "engine_mapping",
  );

  // accountOf only surfaces cooldown strictly after nowUtc.
  const makeAccount = (until) => ({
    scope: { venture: "v1", channel: "c1", account: "a1" },
    platform: "instagram",
    handle: "@alpha",
    display_name: "",
    account_kind: "creator",
    login_route: null,
    connection_state: "connected",
    token_expires_at: "2026-11-01T00:00:00Z",
    sandbox_mechanics: "passed",
    review_submission: "passed",
    audience_visible: "passed",
    quota_cooldown_until: until,
    paused: false,
    paused_reason: null,
    paused_at: null,
    revision: 1,
    updated_at: "2026-10-12T00:00:00Z",
    readiness: { can_publish: true, blockers: [] },
  });
  assert.equal(accountOf(makeAccount("2026-10-12T09:00:00Z"), "2026-10-12T10:00:00Z").readiness.quotaCooldownUntil, null);
  assert.equal(accountOf(makeAccount("2026-10-12T11:00:00Z"), "2026-10-12T10:00:00Z").readiness.quotaCooldownUntil, "2026-10-12T11:00:00Z");

  // rowOf turns mapping errors into an UnreadableRow instead of crashing the whole list.
  const unreadable = rowOf({ raw: 1 }, () => { throw new EngineReadError("engine_mapping", "bad row"); });
  assert.equal(unreadable.readable, false);
  assert.equal(unreadable.reason, "bad row");
});

test("MockDataSource enforces revision compare-and-swap, caption invalidation, draft disclosure/URL rules and failure checks", async () => {
  const ds = new MockDataSource({ latencyMs: 0 });
  const jobs = await ds.listJobs({ fromUtc: "2026-01-01T00:00:00Z", toUtc: "2027-01-01T00:00:00Z" });
  const approvable = jobs.find((j) => j.approval.status === "pending" && mediaReady(j));
  assert.ok(approvable, "fixture must contain a pending job with ready media");

  // Stale revision fails with revision_conflict and leaves state untouched.
  const stale = await ds.approve(approvable.id, approvable.revision + 99, approvable.accountId);
  assert.equal(stale.ok, false);
  assert.equal(stale.error.code, "revision_conflict");
  assert.equal(stale.error.currentRevision, approvable.revision);

  // Wrong account fails with account_mismatch.
  const wrongAcct = await ds.approve(approvable.id, approvable.revision, "wrong-account");
  assert.equal(wrongAcct.ok, false);
  assert.equal(wrongAcct.error.code, "account_mismatch");

  // Valid approve succeeds, then simulateCaptionChange invalidates approval and bumps revision.
  const approved = await ds.approve(approvable.id, approvable.revision, approvable.accountId);
  assert.equal(approved.ok, true);
  assert.equal(approved.value.approval.status, "approved");

  const mutated = await ds.simulateCaptionChange(approvable.id, "Updated caption after approval");
  assert.equal(mutated.ok, true);
  assert.equal(mutated.value.revision, approvable.revision + 1);
  assert.equal(mutated.value.approval.status, "invalidated");
  assert.equal(mutated.value.approval.cause, "caption_changed");

  // Draft rules: disclosure required, then https+host enforced on markDraftPosted.
  const drafts = await ds.listDrafts();
  const redditDraft = drafts.find((d) => d.id === "mock-draft-reddit-comment-001");
  const noPhrase = await ds.approveDraft(redditDraft.id, redditDraft.revision, []);
  assert.equal(noPhrase.ok, false);
  assert.equal(noPhrase.error.code, "not_approvable");

  const approvedDraft = await ds.approveDraft(redditDraft.id, redditDraft.revision, ["disclosure:"]);
  assert.equal(approvedDraft.ok, true);
  assert.equal(approvedDraft.value.state, "approved");

  const badUrl = await ds.markDraftPosted(redditDraft.id, approvedDraft.value.revision, "http://evil.example/post");
  assert.equal(badUrl.ok, false);
  assert.equal(badUrl.error.code, "invalid_input");

  const posted = await ds.markDraftPosted(redditDraft.id, approvedDraft.value.revision, "https://www.reddit.com/r/example/comments/abc123/");
  assert.equal(posted.ok, true);
  assert.equal(posted.value.state, "posted_by_operator");

  // Failure resolution requires reconcile before published_confirmed and note for accepted_as_lost.
  const failures = await ds.listFailures();
  const unknownFailure = failures.find((f) => f.kind === "outcome_unknown" && f.status === "open");
  assert.ok(unknownFailure);
  const premature = await ds.resolveFailure(unknownFailure.id, "published_confirmed", "");
  assert.equal(premature.ok, false);
  assert.equal(premature.error.code, "not_approvable");

  const noNoteLost = await ds.resolveFailure(unknownFailure.id, "accepted_as_lost", "   ");
  assert.equal(noNoteLost.ok, false);
  assert.equal(noNoteLost.error.code, "reason_required");

  // failReads rejects reads.
  const failing = new MockDataSource({ latencyMs: 0, failReads: true });
  await assert.rejects(() => failing.listAccounts());
});

test("package.json enumerates explicit subpath exports pointing to built dist files without wildcard exports (0.1.1 & #1422)", () => {
  const keys = Object.keys(PACKAGE_JSON.exports);
  assert.equal(keys.includes("."), true);
  assert.equal(keys.includes("./data"), true);
  assert.equal(keys.includes("./data/source"), true);
  assert.equal(keys.some((k) => k.includes("*")), false, "exports must not contain wildcards");

  for (const [subpath, target] of Object.entries(PACKAGE_JSON.exports)) {
    if (typeof target === "string") {
      assert.equal(fs.existsSync(path.join(PACKAGE_ROOT, target)), true, `missing export target for ${subpath}: ${target}`);
    } else {
      for (const file of Object.values(target)) {
        assert.equal(fs.existsSync(path.join(PACKAGE_ROOT, file)), true, `missing export target for ${subpath}: ${file}`);
      }
    }
  }

  // Root index must not export screens, components or mock modules.
  const rootDist = fs.readFileSync(path.join(PACKAGE_ROOT, "dist", "index.js"), "utf8");
  assert.doesNotMatch(rootDist, /screens\//);
  assert.doesNotMatch(rootDist, /components\//);
  assert.doesNotMatch(rootDist, /data\/mock\//);
});

test("root and ./data entrypoints are Node-importable and shell IPC fails closed outside Tauri (#1419)", async () => {
  const rootMod = await import("../dist/index.js");
  const dataMod = await import("../dist/data/index.js");

  assert.equal(typeof rootMod.setHostAppName, "function");
  assert.equal(typeof rootMod.setEngineCallTagPrefix, "function");
  assert.equal(typeof dataMod.selectDataSource, "function");
  assert.equal(rootMod.isTauri(), false);

  await assert.rejects(() => rootMod.invoke("channel.list"), /needs the Tauri shell/);

  rootMod.setEngineCallTagPrefix("test-ui-");
  const callResult = await rootMod.engineCall("channel.list", {});
  assert.equal(callResult.ok, false);
  assert.equal(callResult.error.origin, "supervisor");
  assert.equal(typeof callResult.error.message, "string");

  const ds = await dataMod.selectDataSource();
  assert.equal(ds.kind, "daemon");
});

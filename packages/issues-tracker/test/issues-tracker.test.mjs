import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { main, parseArgs, wholeNumber } from "../cli/right-issues.mjs";
import {
  buildModel,
  embedJson,
  fromRestIssues,
  groupOf,
  normaliseGroups,
  noteOf,
  renderHtml,
  safeUrl,
  statusOf,
} from "../tracker.mjs";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PACKAGE_JSON = JSON.parse(fs.readFileSync(path.join(PACKAGE_ROOT, "package.json"), "utf8"));
const CLI_PATH = path.join(PACKAGE_ROOT, "cli", "right-issues.mjs");

test("statusOf prioritizes closed state then STATUS_LABELS precedence case-insensitively", () => {
  assert.equal(statusOf({ state: "closed", labels: ["needs-decision", "blocked"] }), "done");
  assert.equal(statusOf({ state: "CLOSED", labels: [{ name: "needs-adrian" }] }), "done");
  assert.equal(statusOf({ state: "open", labels: ["tracking", "blocked", "needs-adrian"] }), "decision");
  assert.equal(statusOf({ state: "open", labels: [{ name: "NEEDS-LIVE-CHECK" }, { name: "fixed-unverified" }] }), "live");
  assert.equal(statusOf({ state: "open", labels: ["built-needs-check", "blocked"] }), "fixed");
  assert.equal(statusOf({ state: "open", labels: ["blocked-upstream", "tracking"] }), "blocked");
  assert.equal(statusOf({ state: "open", labels: ["tracking"] }), "tracking");
  assert.equal(statusOf({ state: "open", labels: ["unrelated"] }), "open");
});

test("normaliseGroups and groupOf enforce deterministic priority and reject invalid rules", () => {
  const groups = normaliseGroups({
    groups: ["  Hub  ", "hub", "Notch   UI", ""],
    issues: { "42": "notch ui" },
    rules: [["Hub", ["\\bwebsocket\\b"]]],
  });
  assert.deepEqual(groups.groups, ["Hub", "Notch UI"]);

  // Explicit issue mapping beats labels and rules, and uses declared canonical spelling.
  assert.equal(groupOf({ number: 42, title: "websocket", labels: ["group:OtherGroup"] }, groups), "Notch UI");

  // Label prefix priority: group: > component: > feature: > area:, independent of label order.
  assert.equal(groupOf({ number: 1, title: "", labels: ["area:Z", "component:B", "group:hub"] }, groups), "Hub");
  assert.equal(groupOf({ number: 2, title: "", labels: ["area:Beta", "area:Alpha"] }, groups), "Alpha");
  assert.equal(groupOf({ number: 3, title: "", labels: ["area:Alpha", "area:Beta"] }, groups), "Alpha");

  // Title regex fallback, then "Other".
  assert.equal(groupOf({ number: 4, title: "Fix WebSocket reconnect", labels: [] }, groups), "Hub");
  assert.equal(groupOf({ number: 5, title: "Misc cleanup", labels: [] }, groups), "Other");

  assert.throws(() => normaliseGroups({ rules: [["Broken", ["[unterminated"]]] }), /rule "Broken" has an invalid pattern/);
  assert.throws(() => normaliseGroups({ rules: [["MissingPatterns"]] }), /issue-groups rule must be/);
});

test("fromRestIssues drops pull requests, normalises both REST and model shapes, and rejects duplicates", () => {
  const list = fromRestIssues([
    {
      number: 10,
      title: "Real REST issue",
      state: "open",
      labels: [{ name: "area:CLI" }],
      updated_at: "2026-12-20T00:00:00Z",
      closed_at: null,
      html_url: "https://github.com/bogusyogi/rightkit/issues/10",
      body: "Body",
    },
    {
      number: 11,
      title: "PR should be skipped",
      state: "open",
      pull_request: { url: "https://api.github.com/repos/a/b/pulls/11" },
    },
    {
      number: 12,
      title: "Already model shape",
      state: "CLOSED",
      labels: ["done"],
      updatedAt: "2026-12-21T00:00:00Z",
      closedAt: "2026-12-21T01:00:00Z",
      url: "https://github.com/bogusyogi/rightkit/issues/12",
    },
  ]);

  assert.equal(list.length, 2);
  assert.deepEqual(list[0], {
    number: 10,
    title: "Real REST issue",
    state: "OPEN",
    labels: ["area:CLI"],
    updatedAt: "2026-12-20T00:00:00Z",
    closedAt: null,
    url: "https://github.com/bogusyogi/rightkit/issues/10",
    body: "Body",
  });
  assert.equal(list[1].number, 12);
  assert.equal(list[1].closedAt, "2026-12-21T01:00:00Z");

  assert.throws(() => fromRestIssues("not-array"), /JSON array/);
  assert.throws(() => fromRestIssues([{ number: 0, title: "bad" }]), /valid number/);
  assert.throws(() => fromRestIssues([{ number: 5, title: "a" }, { number: 5, title: "b" }]), /#5 appears twice/);
});

test("noteOf strips HTML comments and headings, collapses whitespace and truncates at 280 chars", () => {
  assert.equal(noteOf("<!-- hidden -->\n\n# Heading\n\nFirst   question\nline two.\n\nSecond paragraph."), "First question line two.");
  const longText = "a".repeat(300);
  const note = noteOf(longText);
  assert.equal(note.length, 280);
  assert.equal(note.endsWith("..."), true);
  assert.equal(noteOf("# Only a heading"), "");
});

test("safeUrl, embedJson and renderHtml neutralize dangerous links and script breakouts", () => {
  assert.equal(safeUrl("https://github.com/org/repo/issues/1"), "https://github.com/org/repo/issues/1");
  assert.equal(safeUrl("HTTP://example.com/a"), "HTTP://example.com/a");
  assert.equal(safeUrl("javascript:alert(1)"), "#");
  assert.equal(safeUrl("data:text/html,<script>alert(1)</script>"), "#");
  assert.equal(safeUrl(""), "#");

  const embedded = embedJson({ evil: "</script><script>alert(1)</script>\u2028\u2029" });
  assert.equal(embedded.includes("</script>"), false);
  assert.equal(embedded.includes("\u2028"), false);
  assert.equal(embedded.includes("\u2029"), false);

  const now = new Date("2026-12-29T00:00:00Z");
  const model = buildModel({
    repo: "org/app<script>",
    now,
    closedDays: 14,
    issues: [
      {
        number: 1,
        title: "Need decision </script><img onerror=1>",
        state: "OPEN",
        labels: ["needs-decision", "area:Core"],
        updatedAt: "2026-12-28T00:00:00Z",
        url: "javascript:evil()",
        body: "Should we ship </script> now?",
      },
      {
        number: 2,
        title: "Recent closed without closedAt falls back to updatedAt",
        state: "CLOSED",
        labels: ["area:core"],
        updatedAt: "2026-12-25T00:00:00Z",
        closedAt: null,
        url: "https://github.com/org/app/issues/2",
        body: "Ignored note for closed",
      },
      {
        number: 3,
        title: "Old closed stays in data with recent=false",
        state: "CLOSED",
        labels: [],
        updatedAt: "2026-11-01T00:00:00Z",
        closedAt: "2026-11-01T00:00:00Z",
        url: "https://github.com/org/app/issues/3",
        body: "",
      },
    ],
  });

  assert.equal(model.issues[0].url, "#");
  assert.equal(model.issues[0].note, "Should we ship </script> now?");
  // Undeclared case-differing groups ("Core" vs "core") collapse to smallest code-point spelling ("Core").
  assert.equal(model.issues[0].group, "Core");
  assert.equal(model.issues[1].group, "Core");
  assert.equal(model.issues[1].recent, true);
  assert.equal(model.issues[1].note, "");
  assert.equal(model.issues[2].recent, false);
  assert.deepEqual(model.groups, ["Core", "Other"]);
  assert.deepEqual(model.stats, {
    open: 1,
    needs: 1,
    decisions: 1,
    live: 0,
    built: 0,
    blocked: 0,
    closedWeek: 1,
    closedTotal: 2,
  });

  const html = renderHtml(model, { who: "Reviewer</script>" });
  assert.match(html, /<title>app&lt;script&gt; issues<\/title>/);
  // Only the closing </script> of the page's own single <script> block may appear.
  assert.equal(html.match(/<\/script>/g)?.length, 1);
});

test("parseArgs and wholeNumber validate CLI arguments strictly", () => {
  assert.deepEqual(parseArgs(["--repo=org/app", "--max", "50", "--closed-days=7", "--help"]), {
    repo: "org/app",
    max: "50",
    "closed-days": "7",
    help: true,
  });
  assert.throws(() => parseArgs(["--limit", "10"]), /unknown option: --limit/);
  assert.throws(() => parseArgs(["--repo"]), /--repo needs a value/);
  assert.throws(() => parseArgs(["--repo", "--max", "5"]), /--repo needs a value/);
  assert.throws(() => parseArgs(["positional"]), /unexpected argument: positional/);

  assert.equal(wholeNumber(undefined, "closed-days", 14), 14);
  assert.equal(wholeNumber("0", "closed-days", 14, 0), 0);
  assert.throws(() => wholeNumber("0", "max", undefined, 1), /at least 1/);
  assert.throws(() => wholeNumber("-3", "closed-days", 14), /whole number/);
  assert.throws(() => wholeNumber("3.5", "closed-days", 14), /whole number/);
});

test("main validates local options before calling gh, refuses incomplete fetches without clobbering issues.html, and accepts UTF-8 BOM JSON", () => {
  const tempDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-issues-tracker-")));
  try {
    const outPath = path.join(tempDir, "issues.html");
    const sentinel = "<!-- existing tracker must stay untouched -->\n";
    fs.writeFileSync(outPath, sentinel, "utf8");

    let ghCalled = false;
    const guardDeps = {
      resolveRepo() {
        ghCalled = true;
        return "org/demo";
      },
      fetchIssues() {
        ghCalled = true;
        return { issues: [], total: 0 };
      },
    };

    // Local validation fails before any gh/resolveRepo/fetchIssues call.
    assert.throws(() => main(["--root", tempDir, "--repo", "not a repo"], guardDeps), /not an owner\/name/);
    assert.throws(() => main(["--root", tempDir, "--groups", "missing.json"], guardDeps), /groups file not found/);
    assert.equal(ghCalled, false);
    assert.equal(fs.readFileSync(outPath, "utf8"), sentinel);

    // Incomplete retrieval fails and preserves existing issues.html.
    assert.throws(
      () => main(["--root", tempDir, "--repo", "org/demo", "--out", outPath], {
        fetchIssues: () => ({ issues: [{ number: 1, title: "Only one", state: "OPEN", labels: [], url: "https://github.com/org/demo/issues/1" }], total: 2 }),
      }),
      /issue retrieval is incomplete: fetched 1 of 2/,
    );
    assert.equal(fs.readFileSync(outPath, "utf8"), sentinel);

    // Exceeding --max fails and preserves existing issues.html.
    assert.throws(
      () => main(["--root", tempDir, "--repo", "org/demo", "--out", outPath, "--max", "1"], {
        fetchIssues: () => ({
          issues: [
            { number: 1, title: "One", state: "OPEN", labels: [], url: "https://github.com/org/demo/issues/1" },
            { number: 2, title: "Two", state: "OPEN", labels: [], url: "https://github.com/org/demo/issues/2" },
          ],
          total: 2,
        }),
      }),
      /more than --max 1/,
    );
    assert.equal(fs.readFileSync(outPath, "utf8"), sentinel);

    // Real CLI subprocess: --version and --issues with a UTF-8 BOM file.
    const ver = spawnSync(process.execPath, [CLI_PATH, "--version"], { encoding: "utf8", windowsHide: true });
    assert.equal(ver.status, 0, ver.stderr);
    assert.equal(ver.stdout.trim(), PACKAGE_JSON.version);

    const bomIssuesPath = path.join(tempDir, "issues-bom.json");
    const bomPayload = "\uFEFF" + JSON.stringify([
      {
        number: 7,
        title: "BOM issue",
        state: "open",
        labels: [{ name: "needs-live-run" }, { name: "feature:Sync" }],
        updated_at: "2026-12-28T00:00:00Z",
        html_url: "https://github.com/org/demo/issues/7",
        body: "Verify on Windows.",
      },
    ]);
    fs.writeFileSync(bomIssuesPath, bomPayload, "utf8");

    const cliRun = spawnSync(
      process.execPath,
      [CLI_PATH, "--root", tempDir, "--repo", "org/demo", "--issues", bomIssuesPath, "--out", outPath, "--who", "Owner"],
      { encoding: "utf8", windowsHide: true },
    );
    assert.equal(cliRun.status, 0, cliRun.stderr);
    const written = fs.readFileSync(outPath, "utf8");
    assert.match(written, /<title>demo issues<\/title>/);
    assert.match(written, /BOM issue/);
    assert.match(written, /const WHO="Owner";/);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

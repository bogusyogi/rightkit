import { test } from "node:test";
import assert from "node:assert/strict";
import {
  countEntryMatches,
  countMatches,
  FIND_HIGHLIGHT_CAP,
  findLines,
  findSegments,
  findTextForMarkdown,
  normalizeFindQuery,
  parseSrt,
  srtTimeToSeconds,
  stampToSeconds,
  transcriptEntries,
} from "../dist/reader/find.js";

test("find ignores queries shorter than two characters", () => {
  assert.equal(normalizeFindQuery(""), "");
  assert.equal(normalizeFindQuery("  a  "), "");
  assert.equal(normalizeFindQuery(" ab "), "ab");
  assert.equal(countMatches("a a a a", "a"), 0);
  assert.deepEqual(findSegments("a a", "a"), []);
});

test("count is case-insensitive and non-overlapping", () => {
  assert.equal(countMatches("Hello hello HELLO", "hello"), 3);
  assert.equal(countMatches("aaaa", "aa"), 2);
  assert.equal(countMatches("nothing here", "zebra"), 0);
});

test("segments reproduce the text losslessly with sequential match indexes", () => {
  const text = "one Foo two foo three";
  const segs = findSegments(text, "FOO");
  assert.equal(segs.map((s) => s.value).join(""), text);
  const matches = segs.filter((s) => s.type === "match");
  assert.deepEqual(
    matches.map((m) => (m.type === "match" ? m.index : -1)),
    [0, 1],
  );
  assert.equal(matches.length, countMatches(text, "foo"));
});

test("highlight cap keeps the text intact and stops marking past the cap", () => {
  const text = Array.from({ length: 5 }, () => "word").join(" ");
  const segs = findSegments(text, "word", 2);
  assert.equal(segs.filter((s) => s.type === "match").length, 2);
  assert.equal(segs.map((s) => s.value).join(""), text);
  assert.ok(FIND_HIGHLIGHT_CAP >= 1000, "default cap stays large enough for real transcripts");
});

test("markdown find counts the stripped text the tab renders", () => {
  const md = "# Title\n\n**Hello** world, hello again";
  // The raw markdown has a `**` marker in the way; the stripped text does not.
  assert.equal(countMatches(findTextForMarkdown(md), "hello"), 2);
  assert.equal(findTextForMarkdown(md).includes("**"), false);
});

test("timestamped entries count matches per entry and never count the stamps", () => {
  const detail = {
    text: "",
    timedText: "[00:12] hello there\n[01:05] say hello\nplain hello line",
  };
  const entries = transcriptEntries(detail, true);
  assert.equal(entries.length, 3);
  assert.equal(entries[0]?.seconds, 12);
  assert.equal(countEntryMatches(entries, "hello"), 3);
  // "12" appears in the stamp "[00:12]" but not in any rendered entry text.
  assert.equal(countEntryMatches(entries, "12"), 0);
});

test("untimed view splits on blank lines", () => {
  const entries = transcriptEntries({ text: "first block\n\nsecond block\n\n", timedText: null }, false);
  assert.deepEqual(
    entries.map((e) => e.text),
    ["first block", "second block"],
  );
});

test("stamps and SRT timecodes convert to seconds", () => {
  assert.equal(stampToSeconds("01:02"), 62);
  assert.equal(stampToSeconds("1:00:05"), 3605);
  assert.equal(stampToSeconds("bad"), null);
  assert.equal(srtTimeToSeconds("00:00:01,500"), 1.5);
  assert.equal(srtTimeToSeconds("00:01:00.250"), 60.25);
});

test("SRT parsing yields timed cues and skips malformed blocks", () => {
  const srt = [
    "1",
    "00:00:01,000 --> 00:00:03,000",
    "Hello",
    "there",
    "",
    "not a cue",
    "",
    "2",
    "00:00:04,000 --> 00:00:05,000",
    "Bye",
  ].join("\n");
  const cues = parseSrt(srt);
  assert.equal(cues.length, 2);
  assert.equal(cues[0]?.startS, 1);
  assert.equal(cues[0]?.endS, 3);
  assert.equal(cues[0]?.text, "Hello there");
  assert.equal(cues[1]?.text, "Bye");
});

test("findLines numbers matches across lines and keeps a capped match as plain text", () => {
  const lines = findLines([{ text: "Ab ab" }, { text: "x" }, { text: "ab!" }], "ab", 2);
  assert.deepEqual(lines.map((line) => line.parts), [
    [
      { type: "match", value: "Ab", start: 0, index: 0 },
      { type: "text", value: " " },
      { type: "match", value: "ab", start: 3, index: 1 },
    ],
    [{ type: "text", value: "x" }],
    [
      { type: "text", value: "ab" },
      { type: "text", value: "!" },
    ],
  ]);
});

test("findLines marks up to FIND_HIGHLIGHT_CAP matches by default", () => {
  const [line] = findLines([{ text: "ab".repeat(FIND_HIGHLIGHT_CAP + 1) }], "ab");
  assert.equal(line.parts.filter((part) => part.type === "match").length, FIND_HIGHLIGHT_CAP);
  assert.equal(line.parts.at(-1).type, "text");
});

test("findLines keys stay unique for repeated lines, and a blank query has no parts", () => {
  const entries = [{ time: "0:01", text: "hi" }, { time: "0:01", text: "hi" }, { text: "hi" }];
  const lines = findLines(entries, "  ");
  assert.deepEqual(lines.map((line) => line.key), ["0:01-hi-0", "0:01-hi-1", "p-hi-0"]);
  assert.deepEqual(lines.map((line) => line.parts), [null, null, null]);
  assert.equal(lines[1].entry, entries[1]);
});

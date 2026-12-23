import assert from "node:assert/strict";
import { test } from "node:test";
import type { Kind } from "../../src/queue/contract";
import { localFileType } from "../../src/queue/lib/jobDisplay";
import { audioHostForInput } from "../../src/queue/lib/mediaSelection";
import { sourcePlatform } from "../../src/queue/lib/sourcePlatform";
import { sourceBadge, type WorkspaceSource } from "../../src/queue/lib/workspaceSources";

const saved = (kind: Kind, url: string) =>
  ({ type: "saved", id: "1", title: url, searchText: url, row: { kind, url } }) as WorkspaceSource;

test("a local file is an image, a PDF or neither; a link is never one", () => {
  assert.equal(localFileType("local_file", "/a/Shot.PNG"), "image");
  assert.equal(localFileType("local_file", "/a/b.pdf"), "pdf");
  assert.equal(localFileType("local_file", "/a/b.mp3"), null);
  assert.equal(localFileType("article", "https://example.com/b.pdf"), null);
});

test("the platform comes from the host, else from the kind", () => {
  assert.equal(sourcePlatform("video_url", "https://player.vimeo.com/1"), "vimeo");
  assert.equal(sourcePlatform("video_url", "https://notvimeo.com/1"), undefined);
  assert.equal(sourcePlatform("reel", "abc"), "instagram");
  assert.equal(sourcePlatform("local_file", "/a/b.mp3"), undefined);
});

test("an audio-only host is named by its domain", () => {
  assert.equal(audioHostForInput("https://m.soundcloud.com/a/b"), "soundcloud.com");
  assert.equal(audioHostForInput("https://example.com/a"), undefined);
});

test("each source gets one badge kind, and other local files keep their extension", () => {
  assert.deepEqual(sourceBadge(saved("youtube", "https://youtu.be/a")), { badge: "youtube" });
  assert.deepEqual(sourceBadge(saved("local_file", "/a/b.pdf")), { badge: "pdf" });
  assert.deepEqual(sourceBadge(saved("article", "https://example.com")), { badge: "web" });
  assert.deepEqual(sourceBadge(saved("local_file", "/a/b.mp3")), { badge: "file", extension: "mp3" });
  assert.deepEqual(sourceBadge(saved("video_url", "https://example.com")), { badge: "text" });
});

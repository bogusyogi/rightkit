import { test } from "node:test";
import assert from "node:assert/strict";
import {
  HISTORY_CATEGORY_FILTERS,
  HISTORY_KIND_FILTERS,
  HISTORY_SORTS,
  HISTORY_SOURCE_FILTERS,
} from "../../src/queue/lib/historyPage.ts";

test("history filter and sort values, in menu order", () => {
  assert.deepEqual(HISTORY_KIND_FILTERS, [
    "all", "youtube", "reel", "instagram_post", "carousel", "tiktok", "threads", "facebook",
    "video_url", "media_url", "article", "local_file", "unknown",
  ]);
  assert.deepEqual(HISTORY_CATEGORY_FILTERS, ["all", "media", "social", "document", "web", "other"]);
  assert.deepEqual(HISTORY_SOURCE_FILTERS, ["all", "local", "remote"]);
  assert.deepEqual(HISTORY_SORTS, ["newest", "oldest", "longest", "shortest"]);
});

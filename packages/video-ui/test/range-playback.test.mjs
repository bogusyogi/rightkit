import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { clampRangePlayback, useRangePlayback } from "../dist/hooks/useRangePlayback.js";

function fakeMedia(initialS = 0) {
  let paused = 0;
  return {
    currentTime: initialS,
    pause() {
      paused += 1;
    },
    get pauses() {
      return paused;
    },
  };
}

test("backwards seek below startMs clamps back to startMs while preserving endMs behavior", () => {
  let api;
  function Harness() {
    api = useRangePlayback({ startMs: 2000, endMs: 8000, loop: false });
    return null;
  }
  renderToStaticMarkup(React.createElement(Harness));
  const media = fakeMedia(0);
  api.mediaRef.current = media;

  api.onReady();
  assert.equal(media.currentTime, 2);

  // Backwards seek before startMs must clamp back to startMs without pausing.
  media.currentTime = 0.5;
  api.onTimeChange(0.5);
  assert.equal(media.currentTime, 2);
  assert.equal(media.pauses, 0);

  // Inside [startMs, endMs) leaves playback untouched.
  media.currentTime = 4.5;
  api.onTimeChange(4.5);
  assert.equal(media.currentTime, 4.5);
  assert.equal(media.pauses, 0);

  // Reaching endMs pauses when loop is false.
  media.currentTime = 8.0;
  api.onTimeChange(8.0);
  assert.equal(media.pauses, 1);
});

test("raising startMs while playing clamps currentTime up to the new start", () => {
  const media = fakeMedia(3.0);

  // Range shifts from [2000, 8000] to [5000, 8000] while playing at 3.0s.
  clampRangePlayback(media, media.currentTime, { startMs: 5000, endMs: 8000, loop: false }, { enforceEnd: true });
  assert.equal(media.currentTime, 5.0);
  assert.equal(media.pauses, 0);

  // Shrinking endMs below current position loops back to startMs when loop is true.
  media.currentTime = 7.5;
  clampRangePlayback(media, media.currentTime, { startMs: 5000, endMs: 7000, loop: true }, { enforceEnd: true });
  assert.equal(media.currentTime, 5.0);
  assert.equal(media.pauses, 0);

  // Shrinking endMs below current position pauses when loop is false.
  media.currentTime = 7.5;
  clampRangePlayback(media, media.currentTime, { startMs: 5000, endMs: 7000, loop: false }, { enforceEnd: true });
  assert.equal(media.pauses, 1);
});

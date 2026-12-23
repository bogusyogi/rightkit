import { describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import {
  DEFAULT_MEDIA_PLAYER_LABELS,
  DEFAULT_MEDIA_SPEEDS,
  mediaErrorMessage,
  nextMediaSpeed,
  resolveMediaLabels,
} from "../src/MediaPlayer.js";
import { acquireResource, normalizeResourceHandle } from "../src/adapters.js";
import { resolveIcon } from "../src/icons.js";

describe("resource handles", () => {
  it("accepts plain release functions, handles and nothing", () => {
    const release = vi.fn();
    const plain = normalizeResourceHandle(release);
    plain.update({ dirty: true });
    plain.release();
    expect(release).toHaveBeenCalledOnce();

    const update = vi.fn();
    const rel2 = vi.fn();
    const handle = normalizeResourceHandle({ release: rel2, update });
    handle.update({ dirty: true });
    handle.release();
    expect(update).toHaveBeenCalledWith({ dirty: true });
    expect(rel2).toHaveBeenCalledOnce();

    const none = normalizeResourceHandle(undefined);
    expect(() => {
      none.update({ dirty: false });
      none.release();
    }).not.toThrow();
  });

  it("acquireResource forwards the request and normalizes the result", () => {
    const update = vi.fn();
    const acquire = vi.fn(() => ({ release: () => {}, update }));
    const handle = acquireResource({ acquireResource: acquire }, { kind: "k", dirty: false });
    handle.update({ dirty: true, stateExternalized: true });
    expect(acquire).toHaveBeenCalledWith({ kind: "k", dirty: false });
    expect(update).toHaveBeenCalledWith({ dirty: true, stateExternalized: true });
  });
});

describe("speeds and labels", () => {
  it("cycles through custom speeds and wraps", () => {
    expect(nextMediaSpeed([1, 2, 3], 1)).toBe(2);
    expect(nextMediaSpeed([1, 2, 3], 3)).toBe(1);
    expect(nextMediaSpeed([1, 2, 3], 9)).toBe(1);
    expect(nextMediaSpeed([], 1.5)).toBe(1.5);
    expect(DEFAULT_MEDIA_SPEEDS).toContain(1);
  });

  it("merges partial labels over defaults and ignores undefined", () => {
    const labels = resolveMediaLabels({ errorTitle: "Nope", retry: undefined });
    expect(labels.errorTitle).toBe("Nope");
    expect(labels.retry).toBe(DEFAULT_MEDIA_PLAYER_LABELS.retry);
    expect(DEFAULT_MEDIA_PLAYER_LABELS.errorTitle).toBe("Preview failed");
  });

  it("uses overridden strings for element errors", () => {
    const labels = resolveMediaLabels({ errorUnsupported: "Kodek?" });
    expect(mediaErrorMessage({ error: { code: 4 } } as unknown as HTMLMediaElement, labels)).toBe(
      "Kodek?",
    );
  });
});

describe("icons", () => {
  it("prefers overrides, including null, else the built-in", () => {
    expect(resolveIcon("play", { play: "X" })).toBe("X");
    expect(resolveIcon("play", { play: null })).toBeNull();
    expect(renderToStaticMarkup(<>{resolveIcon("play", {})}</>)).toContain("<svg");
  });
});

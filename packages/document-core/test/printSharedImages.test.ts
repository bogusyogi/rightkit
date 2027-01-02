// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { markupWithSharedImages } from "../src/app/printPipelineShared.js";

describe("pictures on their way to the print window", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("travel as short addresses, and the page keeps its own", () => {
    vi.useFakeTimers();
    const shared: Blob[] = [];
    const revoked: string[] = [];
    vi.stubGlobal(
      "URL",
      Object.assign(class extends URL {}, {
        createObjectURL: (blob: Blob) => `blob:test/${shared.push(blob)}`,
        revokeObjectURL: (url: string) => revoked.push(url),
      }),
    );
    const picture = `data:image/png;base64,${btoa("x".repeat(300_000))}`;
    const host = document.createElement("div");
    host.innerHTML = `<img src="${picture}"><img src="https://site.example/a.png">`;
    host.attachShadow({ mode: "open" }).innerHTML = `<img src="${picture}">`;
    const before = host.innerHTML;

    const { html, shadowHtml } = markupWithSharedImages(host);

    expect(html).toContain('src="blob:test/1"');
    expect(html).toContain('src="https://site.example/a.png"');
    expect(shadowHtml).toContain('src="blob:test/2"');
    expect(html.length + (shadowHtml?.length ?? 0)).toBeLessThan(500);
    expect(shared.map((blob) => [blob.type, blob.size])).toEqual([
      ["image/png", 300_000],
      ["image/png", 300_000],
    ]);
    expect(host.innerHTML).toBe(before);

    expect(revoked).toEqual([]);
    vi.runAllTimers();
    expect(revoked).toEqual(["blob:test/1", "blob:test/2"]);
  });
});

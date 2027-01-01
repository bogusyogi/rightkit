// @vitest-environment jsdom
import { expect, it, vi } from "vitest";

vi.mock("@rightkit/document-core/state/tauriBridge", () => ({ readRelativeAsset: async () => null }));

it("starts the host's scripts before a page's own policy can block them", async () => {
  const { buildInteractivePreviewHtml } = await import("../src/documents/html/htmlInteractive.js");
  const page = `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src 'none'"></head><body><p>Text</p></body></html>`;
  for (const place of [{ target: "part" }, { y: 300 }]) {
    const html = await buildInteractivePreviewHtml(page, "/site/check.html", "session", undefined, place.target, place.y);
    const shown = new DOMParser().parseFromString(html, "text/html");
    const own = shown.querySelector(`meta[content="default-src 'none'"]`) as Element;
    const host = [...shown.querySelectorAll("script")];
    expect(own).not.toBeNull();
    expect(host).toHaveLength(3);
    for (const script of host) {
      expect(script.compareDocumentPosition(own) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
  }
});

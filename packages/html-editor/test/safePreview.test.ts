// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";

const files: Record<string, { mime: string; text: string }> = {
  "style.css": { mime: "text/css", text: "#styled { color: rgb(12, 34, 56); font-size: 33px; }" },
  "pic.png": { mime: "image/png", text: "picture bytes" },
};
vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  readRelativeAsset: async (_document: string, path: string) => {
    const file = files[path];
    return file ? { mime: file.mime, base64: btoa(file.text) } : null;
  },
}));

afterEach(() => {
  document.body.replaceChildren();
});

it("brings the page's own stylesheet and picture into the Safe frame", async () => {
  const { buildPreviewHtml } = await import("../src/documents/html/htmlInline.js");
  const page = `<!doctype html><html><head><link rel="stylesheet" href="style.css"></head>
    <body><h1 id="styled">Title</h1><img id="pic" src="pic.png" alt="pic"></body></html>`;
  const frame = document.createElement("iframe");
  document.body.append(frame);
  const shown = frame.contentDocument as Document;
  shown.open();
  shown.write(await buildPreviewHtml(page, "/site/check.html"));
  shown.close();

  const style = (frame.contentWindow as Window).getComputedStyle(shown.querySelector("#styled") as Element);
  expect([style.color, style.fontSize]).toEqual(["rgb(12, 34, 56)", "33px"]);
  expect(shown.querySelector("#pic")?.getAttribute("src")).toBe(`data:image/png;base64,${btoa("picture bytes")}`);
});

it("reads a stylesheet whose address carries a cache-buster", async () => {
  const { buildPreviewHtml } = await import("../src/documents/html/htmlInline.js");
  const page = `<!doctype html><html><head><link rel="stylesheet" href="style.css?v=3#top"></head><body></body></html>`;
  const shown = await buildPreviewHtml(page, "/site/check.html");
  expect(shown).toContain("font-size: 33px");
});

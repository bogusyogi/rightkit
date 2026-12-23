// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { detectBlankDocxRender } from "../src/documents/docx/docxFallback";

const BOX = { width: 80, height: 16 };

function stubRect(el: Element, rect: { width: number; height: number; left?: number; top?: number }) {
  const left = rect.left ?? 10;
  const top = rect.top ?? 10;
  el.getBoundingClientRect = () =>
    ({ ...rect, left, top, right: left + rect.width, bottom: top + rect.height, x: left, y: top }) as DOMRect;
}

function paint(spanStyle: string, box = BOX) {
  const root = document.createElement("div");
  root.innerHTML = `<div class="layout-page"><span style="${spanStyle}">装箱单 Packing List</span></div>`;
  document.body.append(root);
  const page = root.querySelector(".layout-page")!;
  stubRect(page, { width: 600, height: 800, left: 0, top: 0 });
  stubRect(root.querySelector("span")!, box);
  return root;
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("detectBlankDocxRender", () => {
  it("returns null for visible black text", () => {
    expect(detectBlankDocxRender(paint("color: rgb(0, 0, 0)"), "装箱单")).toBeNull();
  });

  it("flags text with no box", () => {
    expect(detectBlankDocxRender(paint("color: rgb(0, 0, 0)", { width: 0, height: 0 }), "装箱单")).toBe("装箱单");
  });

  it("flags white text on the white page and transparent text", () => {
    expect(detectBlankDocxRender(paint("color: rgb(255, 255, 255)"), "装箱单")).toBe("装箱单");
    expect(detectBlankDocxRender(paint("color: rgba(0, 0, 0, 0)"), "装箱单")).toBe("装箱单");
  });

  it("flags hidden text", () => {
    expect(detectBlankDocxRender(paint("color: rgb(0, 0, 0); visibility: hidden"), "装箱单")).toBe("装箱单");
  });

  it("accepts light text on a dark fill", () => {
    expect(
      detectBlankDocxRender(paint("color: rgb(255, 255, 255); background-color: rgb(20, 20, 20)"), "装箱单"),
    ).toBeNull();
  });

  it("returns null for an empty source and for unpainted non-CJK documents", () => {
    expect(detectBlankDocxRender(paint("color: rgb(0, 0, 0)"), "  ")).toBeNull();
    expect(detectBlankDocxRender(document.createElement("div"), "plain")).toBeNull();
  });

  it("keeps the CJK overlay while no page has painted", () => {
    expect(detectBlankDocxRender(document.createElement("div"), "装箱单")).toBe("装箱单");
  });
});

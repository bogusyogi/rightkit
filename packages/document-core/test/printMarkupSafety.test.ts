// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { localOnlyPrintMarkup } from "../src/app/documentPrinting";

describe("localOnlyPrintMarkup", () => {
  it("removes script and network loads and keeps local pictures, styles and link text", () => {
    const out = localOnlyPrintMarkup(`<html><head><style>p{color:red}</style>
      <style>body{background:u\\72l(https://evil.example/a)}</style></head><body>
      <img src="https://evil.example/?d=1" onerror="steal()" srcset="https://evil.example/b 2x">
      <img src="data:image/png;base64,AAAA">
      <div style="background-image:url('https://evil.example/c')">x</div>
      <svg><image href="https://evil.example/d"></image><rect fill="url(https://evil.example/e#f)"></rect></svg>
      <video poster="//evil.example/g"></video><link rel="stylesheet" href="https://evil.example/h">
      <a href="https://site.example/">read me</a></body></html>`);
    expect(out).not.toContain("evil.example");
    expect(out).not.toContain("onerror");
    expect(out).toContain("p{color:red}");
    expect(out).toContain('src="data:image/png;base64,AAAA"');
    expect(out).toContain("read me</a>");
  });
});

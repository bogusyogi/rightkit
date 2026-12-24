import { describe, expect, it } from "vitest";
import { createMdxPrintRequest, MDX_PRINT_REPLY_MS } from "../src/documents/mdx/mdxProtocol";

describe("createMdxPrintRequest", () => {
  it("takes one reply per request, and none unasked, cancelled or late", () => {
    let time = 100;
    const request = createMdxPrintRequest(() => time);
    expect(request.take()).toBe(false);
    request.open();
    expect(request.take()).toBe(true);
    expect(request.take()).toBe(false);
    request.open();
    request.cancel();
    expect(request.take()).toBe(false);
    request.open();
    time += MDX_PRINT_REPLY_MS;
    expect(request.take()).toBe(false);
  });
});

import { describe, expect, it } from "vitest";
import { ByteBoundedLru } from "../src/documents/markdown/projection/byteBoundedLru";

describe("ByteBoundedLru", () => {
  it("evicts least recently used entries until under budget", () => {
    const cache = new ByteBoundedLru<string, number>(100);
    cache.set("a", 1, 40);
    cache.set("b", 2, 40);
    expect(cache.get("a")).toBe(1); // a is now most recent
    cache.set("c", 3, 40);
    expect(cache.get("b")).toBeUndefined();
    expect(cache.get("a")).toBe(1);
    expect(cache.get("c")).toBe(3);
    expect(cache.bytes).toBe(80);
  });

  it("always keeps the newest entry even when it exceeds the budget", () => {
    const cache = new ByteBoundedLru<string, number>(100);
    cache.set("small", 1, 10);
    cache.set("huge", 2, 500);
    expect(cache.get("small")).toBeUndefined();
    expect(cache.get("huge")).toBe(2);
    expect(cache.size).toBe(1);
  });

  it("replaces an entry without double counting and shrinks with the budget", () => {
    const cache = new ByteBoundedLru<string, number>(100);
    cache.set("a", 1, 30);
    cache.set("a", 2, 50);
    expect(cache.bytes).toBe(50);
    cache.set("b", 3, 30);
    cache.setMaxBytes(40);
    expect(cache.get("a")).toBeUndefined();
    expect(cache.get("b")).toBe(3);
    cache.clear();
    expect(cache.bytes).toBe(0);
  });
});

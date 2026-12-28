import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

// The packed-archive consumer compares the manifest's export keys with its own list, but only at publish time.
it("the consumer recipe lists every export of the package", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  const list = /const surface = (\[.*?\]);/.exec(read("../../../ci/consumers/npm/system-ui/consumer.mjs"))?.[1];
  expect(JSON.parse(list ?? "[]")).toEqual(Object.keys(JSON.parse(read("../package.json")).exports).sort());
});

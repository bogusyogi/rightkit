// rk#1532: a report-only cap below the limit a cache enforces on itself warns forever on a healthy host.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";

test("the Windows compiler-cache fallback cap is not below the 60 GiB limit sccache enforces", () => {
  const { writers } = JSON.parse(fs.readFileSync(new URL("./disk-policy.json", import.meta.url), "utf8"));
  const [cache] = writers.filter((writer) => writer.id === "win-sccache");
  assert.ok(cache.capBytes >= 60 * 1024 ** 3, `${cache.capBytes}`);
});

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (name: string) => readFileSync(join(packageRoot, name), "utf8");
const packageJson = JSON.parse(read("package.json"));

describe("published package contract", () => {
  it("declares the approved dual license and ships both license texts", () => {
    assert.equal(packageJson.license, "MIT OR Apache-2.0");
    for (const file of ["LICENSE-MIT", "LICENSE-APACHE"]) assert.ok(packageJson.files.includes(file), file);
    assert.match(read("LICENSE-MIT"), /MIT License/);
    assert.match(read("LICENSE-APACHE"), /Apache License/);
  });

  it("points consumers at the canonical tracked source directory", () => {
    assert.deepEqual(packageJson.repository, {
      type: "git",
      url: "git+https://github.com/bogusyogi/rightkit.git",
      directory: "packages/platform-ui",
    });
  });
});

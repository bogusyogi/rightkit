// rk#972: @rightkit/legal must not pull the release tool into an app's production install; its CLI finds the app's own copy.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { resolveRightRelease } from "../legal/bin/rust-licenses.mjs";

test("@rightkit/legal declares no dependency on @rightkit/release that an install would follow", () => {
  const manifest = JSON.parse(fs.readFileSync(new URL("../legal/package.json", import.meta.url), "utf8"));
  for (const field of ["dependencies", "peerDependencies", "optionalDependencies"]) {
    assert.equal(manifest[field]?.["@rightkit/release"], undefined, field);
  }
});

test("rust-licenses resolves the app's own @rightkit/release without that declaration", (t) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-legal-release-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "package.json"), "{}");
  assert.throws(() => resolveRightRelease(root), /@rightkit\/release is not installed/);
  const entry = path.join(root, "node_modules", "@rightkit", "release", "cli", "right-release.mjs");
  fs.mkdirSync(path.dirname(entry), { recursive: true });
  fs.writeFileSync(entry, "");
  assert.equal(resolveRightRelease(root), entry);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { assertNotInstalledApp, InstalledAppRefused } from "../dist/installed.js";

test("installed binaries are refused even with the former stage set", () => {
  for (const [platform, root, app] of [
    ["darwin", "/Applications", "/Applications/Sample.app"],
    ["win32", "C:/Program Files", "C:/Program Files/Sample/Sample.exe"],
  ]) {
    for (const stage of ["installed", " InSTalled ", ""]) {
      const options = { platform, roots: [root], env: { RIGHT_RELEASE_QA_STAGE: stage }, canonicalize: p => p };
      assert.throws(() => assertNotInstalledApp(app, options), InstalledAppRefused);
      assert.equal(assertNotInstalledApp(root + "-scratch/sample-dev", options), root + "-scratch/sample-dev");
    }
  }
});

test("the browser utility package cannot select a journey runner", async () => {
  const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  assert.equal(pkg.bin, undefined);
  assert.equal(pkg.exports["./journeys"], undefined);
  await assert.rejects(import(pkg.name + "/journeys"), { code: "ERR_PACKAGE_PATH_NOT_EXPORTED" });
});

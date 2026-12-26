import assert from "node:assert/strict";
import childProcess from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { childFailureText, RELEASE_CHILD_TIMEOUT_MS, releaseChildSync, spawnReleaseWrapper } from "./release-child.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

test("P190: the release time limits are named once and are generous", () => {
  assert.ok(RELEASE_CHILD_TIMEOUT_MS.quick >= 5 * 60 * 1000);
  assert.ok(RELEASE_CHILD_TIMEOUT_MS.long >= 499 * 1000 * 2, "a notarization wait took up to 499 seconds on record");
  assert.ok(Object.isFrozen(RELEASE_CHILD_TIMEOUT_MS));
});

test("P190: a child that never exits is stopped at its deadline and reported as a timeout", (t) => {
  if (process.platform === "win32") t.skip("the hanging child is a POSIX shell");
  const started = Date.now();
  const result = releaseChildSync("sh", ["-c", "exec sleep 30"], { encoding: "utf8", timeout: 300 });
  assert.equal(result.error?.code, "ETIMEDOUT");
  assert.ok(Date.now() - started < 20_000, "the deadline, not the child, ended the call");
  assert.match(childFailureText(result), /ETIMEDOUT|timed out/i);
});

test("P190: a caller's own deadline is kept, and the tier default applies otherwise", (t) => {
  if (process.platform === "win32") t.skip("the probe child is a POSIX shell");
  const kept = releaseChildSync("sh", ["-c", "exit 0"], { encoding: "utf8", timeout: 60_000 });
  assert.equal(kept.status, 0);
  const defaulted = releaseChildSync("sh", ["-c", "echo ok"], { encoding: "utf8" }, "long");
  assert.equal(defaulted.stdout, "ok\n");
});

test("P191: the failure text is the first non-empty of error, stderr, stdout, then status", () => {
  assert.equal(childFailureText({ error: new Error("spawn failed"), stderr: "x" }), "spawn failed");
  assert.equal(childFailureText({ status: 1, stderr: "", stdout: "Invalid" }), "Invalid");
  assert.equal(childFailureText({ status: 1, stderr: "   ", stdout: "" }), "1");
  assert.equal(childFailureText({ status: null, signal: "SIGKILL", stderr: "" }), "SIGKILL");
  assert.equal(childFailureText({ status: 0, stderr: "", stdout: "" }), "0");
});

test("P193: SIGTERM to the release wrapper stops the child it runs", async (t) => {
  if (process.platform === "win32") t.skip("POSIX signals");
  const moduleUrl = pathToFileURL(path.join(here, "release-child.mjs")).href;
  const source = `import { spawnReleaseWrapper } from ${JSON.stringify(moduleUrl)};
spawnReleaseWrapper("sh", ["-c", "echo $$; exec sleep 30"], { stdio: ["ignore", "inherit", "inherit"] });`;
  const wrapper = childProcess.spawn(process.execPath, ["--input-type=module", "-e", source], { stdio: ["ignore", "pipe", "inherit"] });
  t.after(() => { try { wrapper.kill("SIGKILL"); } catch { /* already gone */ } });
  const pid = await new Promise((resolve, reject) => {
    let buffer = "";
    wrapper.stdout.on("data", (chunk) => {
      buffer += chunk;
      if (buffer.includes("\n")) resolve(Number(buffer.split("\n")[0]));
    });
    wrapper.once("exit", () => reject(new Error("wrapper exited before reporting its child")));
  });
  assert.ok(Number.isInteger(pid) && pid > 0);
  const alive = () => { try { process.kill(pid, 0); return true; } catch { return false; } };
  assert.equal(alive(), true);
  wrapper.kill("SIGTERM");
  await new Promise((resolve) => wrapper.once("exit", resolve));
  const deadline = Date.now() + 5000;
  while (alive() && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal(alive(), false, "the child of a terminated wrapper must not keep running");
});

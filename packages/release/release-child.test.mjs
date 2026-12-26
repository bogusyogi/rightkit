import assert from "node:assert/strict";
import childProcess from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { childFailureText, RELEASE_CHILD_TIMEOUT_EXIT, RELEASE_CHILD_TIMEOUT_MS, releaseChildSync, spawnReleaseWrapper } from "./release-child.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const isAlive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
async function waitGone(pid, ms = 5000) {
  const deadline = Date.now() + ms;
  while (isAlive(pid) && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 50));
  return !isAlive(pid);
}

test("P190: the release time limits are named once and are generous", () => {
  assert.ok(RELEASE_CHILD_TIMEOUT_MS.quick >= 5 * 60 * 1000);
  assert.ok(RELEASE_CHILD_TIMEOUT_MS.long >= 499 * 1000 * 2, "a notarization wait took up to 499 seconds on record");
  assert.ok(Object.isFrozen(RELEASE_CHILD_TIMEOUT_MS));
});

test("P190: a child that never exits is ended at its limit and reported as a timeout", (t) => {
  if (process.platform === "win32") t.skip("the hanging child is a POSIX shell");
  const started = Date.now();
  const result = releaseChildSync("sh", ["-c", "exec sleep 30"], { encoding: "utf8", timeout: 300 });
  assert.equal(result.status, RELEASE_CHILD_TIMEOUT_EXIT);
  assert.ok(Date.now() - started < 20_000, "the limit, not the child, ended the call");
  assert.match(childFailureText(result), /timed out/);
});

test("P190: a grandchild started by the child is ended with it, and the call returns within the limit", async (t) => {
  if (process.platform === "win32") t.skip("the process tree is a POSIX shell's");
  const started = Date.now();
  const result = releaseChildSync("sh", ["-c", "sleep 30 & echo $!; wait"], { encoding: "utf8", timeout: 1000 });
  assert.ok(Date.now() - started < 20_000, "a grandchild that holds the pipes must not hold the call");
  assert.equal(result.status, RELEASE_CHILD_TIMEOUT_EXIT);
  const grandchild = Number(result.stdout.trim());
  assert.ok(Number.isInteger(grandchild) && grandchild > 0);
  assert.equal(await waitGone(grandchild), true, "the grandchild must be gone after the limit");
});

test("P190: a caller's own limit is kept, and the tier default applies otherwise", (t) => {
  if (process.platform === "win32") t.skip("the probe child is a POSIX shell");
  const kept = releaseChildSync("sh", ["-c", "exit 0"], { encoding: "utf8", timeout: 60_000 });
  assert.equal(kept.status, 0);
  const defaulted = releaseChildSync("sh", ["-c", "echo ok"], { encoding: "utf8" }, "long");
  assert.equal(defaulted.stdout, "ok\n");
  assert.equal(defaulted.status, 0);
});

test("P191: the failure text is the first non-empty of error, stderr, stdout, then status", () => {
  assert.equal(childFailureText({ error: new Error("spawn failed"), stderr: "x" }), "spawn failed");
  assert.equal(childFailureText({ status: 1, stderr: "", stdout: "Invalid" }), "Invalid");
  assert.equal(childFailureText({ status: 1, stderr: "   ", stdout: "" }), "1");
  assert.equal(childFailureText({ status: null, signal: "SIGKILL", stderr: "" }), "SIGKILL");
  assert.equal(childFailureText({ status: 0, stderr: "", stdout: "" }), "0");
});

for (const signal of ["SIGTERM", "SIGHUP"]) test(`P193: ${signal} to the release wrapper ends its child and the child's grandchild`, async (t) => {
  if (process.platform === "win32") t.skip("POSIX signals");
  const moduleUrl = pathToFileURL(path.join(here, "release-child.mjs")).href;
  const source = `import { spawnReleaseWrapper } from ${JSON.stringify(moduleUrl)};
spawnReleaseWrapper("sh", ["-c", "sleep 30 & echo $!; wait"], { stdio: ["ignore", "inherit", "inherit"] });`;
  const wrapper = childProcess.spawn(process.execPath, ["--input-type=module", "-e", source], { stdio: ["ignore", "pipe", "inherit"] });
  t.after(() => { try { wrapper.kill("SIGKILL"); } catch { /* already gone */ } });
  const grandchild = await new Promise((resolve, reject) => {
    let buffer = "";
    wrapper.stdout.on("data", (chunk) => {
      buffer += chunk;
      if (buffer.includes("\n")) resolve(Number(buffer.split("\n")[0]));
    });
    wrapper.once("exit", () => reject(new Error("wrapper exited before reporting its grandchild")));
  });
  assert.ok(Number.isInteger(grandchild) && grandchild > 0);
  assert.equal(isAlive(grandchild), true);
  wrapper.kill(signal);
  await new Promise((resolve) => wrapper.once("exit", resolve));
  assert.equal(await waitGone(grandchild), true, "the grandchild of a terminated wrapper must not keep running");
});

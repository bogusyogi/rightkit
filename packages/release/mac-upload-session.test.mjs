import assert from "node:assert/strict";
import { test } from "node:test";
import { needsMacDesktopSession, relayUpload, RELAYED } from "./mac-upload-session.mjs";

test("only an SSH login on a Mac without its own credentials is relayed, and only once", () => {
  const ssh = { SSH_CONNECTION: "a" };
  assert.equal(needsMacDesktopSession({ platform: "darwin", env: ssh }), true);
  assert.equal(needsMacDesktopSession({ platform: "darwin", env: {} }), false);
  assert.equal(needsMacDesktopSession({ platform: "win32", env: ssh }), false);
  assert.equal(needsMacDesktopSession({ platform: "darwin", env: { ...ssh, [RELAYED]: "1" } }), false);
  assert.equal(needsMacDesktopSession({ platform: "darwin", env: { ...ssh, GH_TOKEN: "x" } }), false);
});

test("the relayed run gets the same arguments, no SSH marker and no secret, and its result is passed on", () => {
  let seen;
  const text = { out: "", err: "" };
  const sink = (name) => ({ write: (part) => { text[name] += part; } });
  const relay = (result) => relayUpload({
    script: "/x/upload-release.mjs", args: ["--dry-run"], cwd: "/app",
    env: { PATH: "/bin", SSH_TTY: "t", SOME_API_TOKEN: "s", RIGHT_RELEASE_NOTES: "n" },
    run: (request) => { seen = request; return result; }, out: sink("out"), err: sink("err"),
  });
  assert.equal(relay({ status: 3, signal: null, stdout: "plan\n", stderr: "why\n" }), 3);
  assert.deepEqual(seen.args, ["/x/upload-release.mjs", "--dry-run"]);
  assert.equal(seen.cwd, "/app");
  assert.deepEqual(seen.env, { PATH: "/bin", RIGHT_RELEASE_NOTES: "n", [RELAYED]: "1" });
  assert.equal(text.out, "plan\n");
  assert.match(text.err, /why\n$/);
  assert.equal(relay({ status: 0, signal: null, stdout: "", stderr: "" }), 0);
  assert.equal(relay({ status: null, signal: "SIGTERM", stdout: "", stderr: "", error: new Error("timed out") }), 1);
});

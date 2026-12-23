// `right-release kill-processes`: process names are validated, the platform's stop command is built
// from them, and the door refusal stops the command before anything runs.
import assert from "node:assert/strict";
import { test } from "node:test";
import { main, stopCommands, validateProcessNames } from "./kill-processes.mjs";

test("process names are plain names; a path, a pattern or an empty list is refused", () => {
  assert.deepEqual(validateProcessNames(["example-app", "example-app-engine"], "x"), ["example-app", "example-app-engine"]);
  assert.throws(() => validateProcessNames([], "stopProcesses.mac"), /must be a non-empty list/);
  assert.throws(() => validateProcessNames(undefined, "stopProcesses.win"), /must be a non-empty list/);
  assert.throws(() => validateProcessNames(["bin/app"], "stopProcesses.mac"), /plain process name/);
  assert.throws(() => validateProcessNames(["app*"], "stopProcesses.mac"), /plain process name/);
  assert.throws(() => validateProcessNames(["app name"], "stopProcesses.mac"), /plain process name/);
});

test("mac uses an exact-name pkill; win uses taskkill by image name", () => {
  assert.deepEqual(stopCommands(["example-app"], "mac"), [{ cmd: "pkill", args: ["-x", "example-app"], options: { stdio: "ignore" } }]);
  assert.deepEqual(stopCommands(["example-app.exe"], "win"), [{ cmd: "taskkill", args: ["/F", "/IM", "example-app.exe"], options: { stdio: "ignore", windowsHide: true } }]);
});

test("a missing config is refused before any process is signalled (the door refusal path is not exercised here)", async () => {
  const calls = [];
  await assert.rejects(
    main(["--platform", "mac", "--config", "/nonexistent/right-release.config.mjs"], {
      doorRefusal: () => "refused by hand",
      run: (cmd, args) => calls.push([cmd, args]),
    }),
  );
  assert.deepEqual(calls, []);
});

test("an unknown argument is refused", async () => {
  await assert.rejects(main(["--bogus", "x"], { run: () => {} }), /unknown kill-processes argument/);
});

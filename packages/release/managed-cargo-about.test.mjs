import assert from "node:assert/strict";
import test from "node:test";
import { runCargoAsync, runCargoSync } from "./managed-cargo.mjs";

const NON_COMPILING_CASES = [
  { subcommand: "about", args: ["about", "generate", "--frozen", "--fail", "--manifest-path", "Cargo.toml", "legal/rust-licenses.hbs"] },
  { subcommand: "update", args: ["update", "--manifest-path", "Cargo.toml", "-p", "rightkit-daemon", "--precise", "0.9.7"] },
  { subcommand: "generate-lockfile", args: ["generate-lockfile", "--manifest-path", "Cargo.toml"] },
];

test("cargo about, update, and generate-lockfile are non-compiling and run directly on macOS, Windows, and Linux without the retired runtime client", () => {
  for (const { subcommand, args } of NON_COMPILING_CASES) {
    for (const platform of ["darwin", "win32", "linux"]) {
      const calls = [];
      const res = runCargoSync(
        args,
        { env: { PATH: "/usr/bin:/bin" } },
        {
          platform,
          exists: () => false,
          spawn: (command, spawnedArgs, options) => {
            calls.push({ command, args: spawnedArgs, options });
            return { status: 0, stdout: "ok", stderr: "" };
          },
        },
      );
      assert.equal(res.status, 0, `${subcommand} on ${platform}: expected status 0, got ${res.status} (${res.stderr})`);
      assert.equal(res.error, undefined, `${subcommand} on ${platform}: unexpected broker refusal error`);
      assert.equal(calls.length, 1);
      assert.equal(calls[0].command, "cargo");
      assert.equal(calls[0].args[0], subcommand);
    }
  }
});

test("runCargoAsync treats cargo about, update, and generate-lockfile as non-compiling without requiring the retired runtime client", async () => {
  for (const { subcommand, args } of NON_COMPILING_CASES) {
    const calls = [];
    const res = await runCargoAsync(
      args,
      { env: { PATH: "/usr/bin:/bin" } },
      {
        platform: "darwin",
        exists: () => false,
        spawnAsync: async (command, spawnedArgs) => {
          calls.push({ command, args: spawnedArgs });
          return { status: 0, signal: null, stdout: "ok", stderr: "" };
        },
      },
    );
    assert.equal(res.status, 0, `${subcommand}: expected status 0`);
    assert.equal(res.error, undefined, `${subcommand}: unexpected error`);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].command, "cargo");
    assert.equal(calls[0].args[0], subcommand);
  }
});

test("compiling cargo subcommands still refuse on macOS outside a gate step when no runtime client exists", () => {
  let spawned = false;
  const res = runCargoSync(
    ["build", "--release", "--locked"],
    { env: { PATH: "/usr/bin:/bin" } },
    {
      platform: "darwin",
      exists: () => false,
      spawn: () => { spawned = true; return { status: 0, stdout: "", stderr: "" }; },
    },
  );
  assert.equal(spawned, false);
  assert.equal(res.error?.code, "RK_BROKER_UNAVAILABLE");
});

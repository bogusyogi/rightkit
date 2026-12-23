// A snapshot stage's steps at the door (rustright#190, rightkit#1301): a carried adapter step's declared environment rides the request, named in
// RUSTRIGHT_ADAPTER_ENV, and signing material and the signing-properties file path never do. The inputs are constructed; no client or broker runs.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { ADAPTER_ENV_SIGNING_FILE, ADAPTER_ENV_UNSET, ADAPTER_ENV_VAR, SIGNING_FILE_ENV, adapterEnvLaunch, isSigningFileEnvKey } from "./adapter-env.mjs";
import { BUILD_LAUNCH_REFUSED, buildLaunch } from "./build-launch.mjs";
import { SHIM_MAP_SCHEMA } from "./cargo-target-shim.mjs";
import { CARRIED_CARGO_MAP_ENV } from "./stage-seam.mjs";
import { managedRuntimeClient } from "./managed-roots.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ADAPTER_RUN = path.join(HERE, "carried-adapter-run.mjs");
const ARGS = ["run", "build"];

test("the door names exactly the step's declared variables in RUSTRIGHT_ADAPTER_ENV; a step with no env gets none", () => {
  assert.deepEqual(adapterEnvLaunch(undefined), {});
  assert.deepEqual(adapterEnvLaunch({}), {});
  assert.deepEqual(adapterEnvLaunch({ OTHER_FLAG: "2", APP_FLAG: "1" }), { [ADAPTER_ENV_VAR]: "APP_FLAG,OTHER_FLAG", APP_FLAG: "1", OTHER_FLAG: "2" });
  assert.throws(() => adapterEnvLaunch({ APP_FLAG: undefined }), (e) => e.code === ADAPTER_ENV_UNSET);
  assert.throws(() => adapterEnvLaunch({ "A,B": "1" }), (e) => e.code === "RK_ADAPTER_ENV_INVALID");
});

test("build-launch: a carried adapter step's launch carries RUSTRIGHT_ADAPTER_ENV for exactly the env the step declares, a step with none carries no such variable, and signing material is refused at the door", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-env-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const mapFile = path.join(dir, "map.json");
  fs.writeFileSync(mapFile, JSON.stringify({ schema: SHIM_MAP_SCHEMA, mode: "broker", broker: {}, ledgerDir: path.join(dir, "ledger"), workspaces: {} }));
  const CLIENT = "/managed/agent-bin/rustright";
  const managed = { platform: "darwin", exists: (p) => p === CLIENT, which: (c) => (c === "rustright" ? [CLIENT] : []) };
  const snapshot = { ...managed, env: { PATH: "/managed/agent-bin", [CARRIED_CARGO_MAP_ENV]: mapFile } };
  const plain = { ...managed, env: { PATH: "/managed/agent-bin" } };
  // With env: carried on the snapshot route, and the client's `run` elsewhere.
  assert.deepEqual(buildLaunch("pnpm", ARGS, { ...snapshot, stepEnv: { APP_FLAG: "1" } }), { command: process.execPath, args: [ADAPTER_RUN, "rightkit-pnpm", "--", ...ARGS], env: { [ADAPTER_ENV_VAR]: "APP_FLAG", APP_FLAG: "1" } });
  assert.deepEqual(buildLaunch("pnpm", ARGS, { ...plain, stepEnv: { APP_FLAG: "1" } }), { command: CLIENT, args: ["run", "rightkit-pnpm", "--", ...ARGS], env: { [ADAPTER_ENV_VAR]: "APP_FLAG", APP_FLAG: "1" } });
  assert.equal(buildLaunch("node", ["scripts/x.mjs"], { ...snapshot, stepEnv: { APP_FLAG: "1" }, cwd: "/app" }).env[ADAPTER_ENV_VAR], "APP_FLAG");
  // The same step through `rustright run <adapter> --` keeps its env.
  assert.equal(buildLaunch("rustright", ["run", "rightkit-pnpm", "--", ...ARGS], { ...snapshot, stepEnv: { APP_FLAG: "1" } }).env[ADAPTER_ENV_VAR], "APP_FLAG");
  // No env declared: no RUSTRIGHT_ADAPTER_ENV (and no env key at all), whatever else the step's own environment holds.
  for (const stepEnv of [undefined, {}]) {
    const launch = buildLaunch("pnpm", ARGS, { ...snapshot, stepEnv });
    assert.equal(Object.hasOwn(launch, "env"), false);
    assert.equal(JSON.stringify(launch).includes(ADAPTER_ENV_VAR), false);
  }
  assert.equal(Object.hasOwn(buildLaunch("pnpm", ARGS, { ...plain, env: { ...plain.env, APP_FLAG: "ambient" } }), "env"), false, "an ambient variable is not a step's declared env");
  // Signing material with a value never rides an adapter request: refused at the door with the coded reason, the value unprinted.
  assert.throws(() => buildLaunch("pnpm", ARGS, { ...snapshot, stepEnv: { TAURI_SIGNING_PRIVATE_KEY: "made-up-key" } }), (e) => e.code === BUILD_LAUNCH_REFUSED && e.reason === "RK_ADAPTER_ENV_SIGNING" && e.message.includes("TAURI_SIGNING_PRIVATE_KEY") && !e.message.includes("made-up-key"));
});

test("[RA-08] the signing-properties file handoff is never an adapter environment: a step may not declare it", () => {
  assert.equal(SIGNING_FILE_ENV, "RIGHTKIT_ANDROID_SIGNING_PROPERTIES");
  const path = "/private/rk-android-sign-x/signing.properties";
  for (const name of [SIGNING_FILE_ENV, SIGNING_FILE_ENV.toLowerCase()]) {
    assert.equal(isSigningFileEnvKey(name), true, name);
    assert.throws(() => adapterEnvLaunch({ [name]: path }), (e) => e.code === ADAPTER_ENV_SIGNING_FILE && !e.message.includes(path), name);
    assert.throws(() => adapterEnvLaunch({ [name]: "" }), (e) => e.code === ADAPTER_ENV_SIGNING_FILE, "even an empty declaration is refused");
  }
  assert.equal(isSigningFileEnvKey("RIGHTKIT_ANDROID_SIGNING_PROPERTIES_OTHER"), false);
});

test("[RA-08] through the door a Gradle step's own signing-file variable is refused before launch, naming the typed code; a step with no environment sends none", (t) => {
  const project = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gradle-env-")));
  t.after(() => fs.rmSync(project, { recursive: true, force: true }));
  fs.mkdirSync(path.join(project, "gradle", "wrapper"), { recursive: true });
  fs.writeFileSync(path.join(project, "gradle", "wrapper", "gradle-wrapper.properties"), `distributionSha256Sum=${"b".repeat(64)}\n`);
  const env = { PATH: "/usr/bin", HOME: "/Users/rk" };
  const client = managedRuntimeClient(env, "darwin", () => true);
  const gradle = { env, platform: "darwin", exists: (p) => p === client, which: (c) => (c === "rustright" ? ["/elsewhere/rustright"] : []), readFile: () => "", cwd: project };
  assert.throws(() => buildLaunch("./gradlew", ["--offline", ":app:assembleDebug"], { ...gradle, stepEnv: { [SIGNING_FILE_ENV]: "/private/x/signing.properties" } }), (e) => e.code === BUILD_LAUNCH_REFUSED && e.reason === ADAPTER_ENV_SIGNING_FILE && !e.message.includes("/private/x"));
  const clean = buildLaunch("./gradlew", ["--offline", ":app:assembleDebug"], gradle);
  assert.equal(clean.command, client);
  assert.equal(clean.env, undefined, "no RUSTRIGHT_ADAPTER_ENV, no variable");
});
// A rightkit-qa step is refused on every route (GATE-CONTRACT GC-A07): build-launch.test.mjs.

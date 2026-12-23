// [GB-51] the native tools' launch route (build-launch.mjs, native-adapters.mjs): each declared tool is one job of its own broker adapter with
// relative argv, and a path outside the step's directory is refused before anything is sent. Constructed inputs; no client or broker runs.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { BUILD_LAUNCH_REFUSED, buildLaunch, createNativeRunner } from "./build-launch.mjs";
import { SHIM_MAP_SCHEMA } from "./cargo-target-shim.mjs";
import { managedRuntimeClient } from "./managed-roots.mjs";
import { NATIVE_ADAPTERS } from "./native-adapters.mjs";
import { CARRIED_CARGO_MAP_ENV } from "./stage-seam.mjs";

test("[GB-51] the launch route: each declared tool is one carried job of its own adapter; paths are made relative to the step's directory; a path outside the step's directory and a tool with no adapter are refused before anything is sent", (t) => {
  // A real application directory (the broker's file rules are judged on it: the Gradle wrapper's pin) and a Mac host whose installed runtime client is where managedRuntimeClient finds it; the
  // `rustright` on PATH is another file and is never the one a native step launches.
  const APP = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-native-route-")));
  t.after(() => fs.rmSync(APP, { recursive: true, force: true }));
  fs.mkdirSync(path.join(APP, "android", "gradle", "wrapper"), { recursive: true });
  fs.writeFileSync(path.join(APP, "android", "gradle", "wrapper", "gradle-wrapper.properties"), `distributionSha256Sum=${"c".repeat(64)}\n`);
  fs.writeFileSync(path.join(APP, "ExportOptions.plist"), '<?xml version="1.0"?><plist><dict><key>destination</key><string>export</string></dict></plist>');
  const MAC_ENV = { PATH: "/managed/agent-bin", HOME: "/Users/rk" };
  const CLIENT = managedRuntimeClient(MAC_ENV, "darwin", () => true);
  const managed = { env: MAC_ENV, platform: "darwin", exists: (p) => p === CLIENT, which: (c) => (c === "rustright" ? ["/managed/agent-bin/rustright"] : []), cwd: APP };
  const go = (tool, args, over = {}) => buildLaunch(tool, args, { ...managed, ...over });
  const run = (tool, args, over) => { const launch = go(tool, args, over); assert.equal(launch.command, CLIENT, `${tool}: the executor's managed runtime client`); return launch.args; };
  assert.deepEqual(run("xcodegen", ["generate", "--spec", `${APP}/ios/project.yml`, "--project", `${APP}/ios`]), ["run", "rightkit-xcodegen", "--", "generate", "--spec", "ios/project.yml", "--project", "ios"]);
  assert.deepEqual(run("xcodebuild", ["-project", `${APP}/ios/A.xcodeproj`, "-scheme", "A", "-configuration", "Debug", "-destination", "generic/platform=iOS Simulator", "DEVELOPMENT_TEAM=ABCDE12345", "build"]), ["run", "rightkit-xcodebuild", "--", "-project", "ios/A.xcodeproj", "-scheme", "A", "-configuration", "Debug", "-destination", "generic/platform=iOS Simulator", "DEVELOPMENT_TEAM=ABCDE12345", "build"]);
  assert.deepEqual(run("./gradlew", [":app:assembleDebug", "--offline"], { cwd: `${APP}/android` }), ["run", "rightkit-gradle", "--", ":app:assembleDebug", "--offline"]);
  // CMake: the configure names its source only (the broker names the build tree and the install prefix); `--build` and `--install` are modes that name no directory.
  assert.deepEqual(run("cmake", ["-S", `${APP}/src`, "-DCMAKE_BUILD_TYPE=Release", "-G", "Ninja"]), ["run", "rightkit-cmake", "--", "-S", "src", "-DCMAKE_BUILD_TYPE=Release", "-G", "Ninja"]);
  assert.deepEqual(run("cmake", ["--build", "--config", "Release", "--target", "whisper", "--parallel"]), ["run", "rightkit-cmake", "--", "--build", "--config", "Release", "--target", "whisper", "--parallel"]);
  assert.deepEqual(run("cmake", ["--install", "--config", "Release"]), ["run", "rightkit-cmake", "--", "--install", "--config", "Release"]);
  // The archive, export and test shapes the broker now takes (RA-09), with the options file made relative.
  assert.deepEqual(run("xcodebuild", ["-project", `${APP}/ios/A.xcodeproj`, "-scheme", "A", "archive"]).slice(-1), ["archive"]);
  assert.deepEqual(run("xcodebuild", ["-exportArchive", "-exportOptionsPlist", `${APP}/ExportOptions.plist`]), ["run", "rightkit-xcodebuild", "--", "-exportArchive", "-exportOptionsPlist", "ExportOptions.plist"]);
  assert.deepEqual(run("xcodebuild", ["-scheme", "A", "-testPlan", "UI", "-only-testing:AUITests/Login", "test"]).slice(3), ["-scheme", "A", "-testPlan", "UI", "-only-testing:AUITests/Login", "test"]);
  // The adapter grammar is the broker's to judge (22b32a621). Still refused here: a path outside the step's directory and a tool no adapter runs.
  const refused = (tool, args, re, over) => assert.throws(() => go(tool, args, over), (e) => e.code === BUILD_LAUNCH_REFUSED && re.test(e.message), `${tool} ${args.join(" ")}`);
  refused("xcodebuild", ["-project", "/etc/A.xcodeproj", "-scheme", "A", "build"], /is outside the step's directory/);
  refused("cmake", ["-S", "/tmp/elsewhere"], /outside the step's directory/);
  refused("make", ["x"], /no broker adapter runs this command yet/);
});

const NATIVE_CASES = (snapshot) => [
  ["xcodegen", ["generate", "--spec", `${snapshot}/project.yml`, "--project", snapshot], "rightkit-xcodegen", ["generate", "--spec", "project.yml", "--project", "."]],
  ["xcodebuild", ["-project", `${snapshot}/A.xcodeproj`, "-scheme", "A", "build"], "rightkit-xcodebuild", ["-project", "A.xcodeproj", "-scheme", "A", "build"]],
  ["./gradlew", [":app:assembleDebug"], "rightkit-gradle", [":app:assembleDebug"]],
  ["cmake", ["-S", `${snapshot}/src`], "rightkit-cmake", ["-S", "src"]],
];

test("data: [GB-51] the door sends each native tool as one snapshot-bound adapter job with the registered, relative argv; a step's own environment rides the request; the `rustright run <adapter> --` spelling is judged by the same rules", () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-native-door-")));
  try {
    const checkout = path.join(root, "checkout"); const snapshot = path.join(root, "snapshots", "0123456789abcdef"); const client = path.join(root, "rustright");
    for (const d of [checkout, snapshot]) fs.mkdirSync(d, { recursive: true });
    fs.mkdirSync(path.join(snapshot, "gradle", "wrapper"), { recursive: true });
    fs.writeFileSync(path.join(snapshot, "gradle", "wrapper", "gradle-wrapper.properties"), `distributionSha256Sum=${"d".repeat(64)}\n`);
    const mapFile = path.join(root, "map.json");
    fs.writeFileSync(mapFile, JSON.stringify({ schema: SHIM_MAP_SCHEMA, mode: "broker", broker: { snapshot: { path: snapshot }, checkout }, ledgerDir: path.join(root, "ledger"), workspaces: {} }));
    const env = { PATH: root, HOME: process.env.HOME, RUSTRIGHT_CALLING_GATE: "/gate/bin/rightkit-gate.mjs", [CARRIED_CARGO_MAP_ENV]: mapFile };
    const door = (tool, args, over = {}) => buildLaunch(tool, args, { env, platform: "darwin", exists: (p) => p === client, cwd: snapshot, ...over });
    for (const [tool, args, adapter] of NATIVE_CASES(snapshot)) {
      const launch = door(tool, args);
      assert.equal(path.basename(launch.args[0]), "carried-adapter-run.mjs", tool);
      assert.deepEqual(launch.args.slice(1, 3), [adapter, "--"], tool);
    }
    assert.deepEqual(door("cmake", ["--build"], { stepEnv: { MY_FLAG: "1" } }).env, { RUSTRIGHT_ADAPTER_ENV: "MY_FLAG", MY_FLAG: "1" });
    assert.deepEqual(door("rustright", ["run", "rightkit-cmake", "--", "--build", "--config", "Release"]).args.slice(1, 3), ["rightkit-cmake", "--"]);
    assert.throws(() => door("rustright", ["run", "rightkit-cmake", "--", "-S", "/tmp/elsewhere"]), (e) => e.code === BUILD_LAUNCH_REFUSED);
    assert.equal(createNativeRunner({ cwd: snapshot, env, platform: "darwin", exists: (p) => p === client }).run("./gradlew", [":app:assembleDebug"], { signingFile: "/private/x/signing.properties" }).refusal.code, "RK_NATIVE_SIGNING_FILE_UNSUPPORTED");
    assert.ok(NATIVE_ADAPTERS.cmake.executable.length > 0);
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

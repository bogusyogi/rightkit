import assert from "node:assert/strict";
import * as fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { bundleOwning, runMacGuiNotarization, runMacGuiSigning } from "./macos-signing-session.mjs";

const IDENTITY = "Developer ID Application: Orthic Labs (6KLGD3LLKF)";

// A home disk and an "external" disk the agent cannot reach: the external one reports another device number.
function world() {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-agent-staging-"));
  const home = path.join(root, "home");
  const external = path.join(root, "external");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(external, { recursive: true });
  const io = { ...fs, statSync(file, ...rest) {
    const stat = fs.statSync(file, ...rest);
    return path.resolve(file).startsWith(external) ? Object.assign(Object.create(Object.getPrototypeOf(stat)), stat, { dev: stat.dev + 1 }) : stat;
  } };
  if (process.platform === "win32") {
    // NTFS has no POSIX mode bits. Remember the modes this fixture actually
    // requests, so a missing chmod still fails the private-directory check.
    const modes = new Map();
    io.chmodSync = (file, mode) => { fs.chmodSync(file, mode); modes.set(path.resolve(file), mode); };
    io.lstatSync = (file, ...rest) => {
      const stat = fs.lstatSync(file, ...rest);
      stat.mode = (stat.mode & ~0o777) | (modes.get(path.resolve(file)) ?? 0o755);
      return stat;
    };
  }
  const run = (command, args) => {
    assert.equal(command, "/usr/bin/ditto");
    fs.mkdirSync(path.dirname(args[1]), { recursive: true });
    fs.cpSync(args[0], args[1], { recursive: true });
    return { status: 0, stdout: "", stderr: "" };
  };
  const temp = fs.realpathSync(os.tmpdir());
  const copyOf = (file) => assert.ok(file.startsWith(path.join(temp, "rk-sign-")) && !file.startsWith(external), `agent works on its own copy, not ${file}`);
  return { root, home, external, io, run, copyOf, options: { io, run, home, uid: fs.statSync(home).uid, allowedRoots: [temp] } };
}
const codesign = (file) => ["--force", "--options", "runtime", "--timestamp", "--sign", IDENTITY, file];

test("agent codesign of code on another disk signs a private copy, inside out, and swaps it back", () => {
  const w = world();
  const app = path.join(w.external, "Hub.app");
  const exe = path.join(app, "Contents/MacOS/hub");
  fs.mkdirSync(path.dirname(exe), { recursive: true });
  fs.writeFileSync(exe, "unsigned");
  fs.writeFileSync(path.join(app, "Contents/Info.plist"), "<plist/>");
  const seen = [];
  const request = (plan) => {
    assert.equal(plan.items.length, 1, "staged items go one per request");
    const file = plan.items[0].path;
    w.copyOf(file);
    assert.ok(plan.allowedRoots.some((root) => file.startsWith(root)));
    if (file.endsWith("hub")) {
      assert.equal(fs.readFileSync(exe, "utf8"), "unsigned");
      assert.ok(file.endsWith(path.join("Hub.app", "Contents", "MacOS", "hub")), "a main executable is signed inside its bundle copy");
      assert.ok(fs.existsSync(path.join(file, "../../Info.plist")));
      fs.writeFileSync(file, "signed exe");
    }
    else {
      assert.equal(fs.readFileSync(path.join(file, "Contents/MacOS/hub"), "utf8"), "signed exe", "the bundle is copied after its executable came back");
      fs.writeFileSync(path.join(file, "Contents/CodeResources"), "sealed");
    }
    seen.push(file);
    return { schema: 1, ok: true, results: [{ status: 0, stdout: "", stderr: `${file}: replacing existing signature\n` }] };
  };
  const results = runMacGuiSigning({ ...w.options, kind: "codesign", commands: [codesign(exe), codesign(app)], request });
  assert.equal(seen.length, 2);
  assert.equal(fs.readFileSync(exe, "utf8"), "signed exe");
  assert.equal(fs.readFileSync(path.join(app, "Contents/CodeResources"), "utf8"), "sealed");
  assert.deepEqual(results.map((r) => r.stderr), [`${exe}: replacing existing signature\n`, `${app}: replacing existing signature\n`]);
  assert.deepEqual(fs.readdirSync(w.external), ["Hub.app"], "no leftover swap folders");
  assert.ok(seen.every((file) => !fs.existsSync(file)), "the private copies are removed");
});

test("code on the home disk goes to the agent in place, in one request", () => {
  const w = world();
  const a = path.join(w.home, "a"), b = path.join(w.home, "b");
  fs.writeFileSync(a, "x"); fs.writeFileSync(b, "y");
  const plans = [];
  w.options.allowedRoots = [w.root];
  const request = (plan) => { plans.push(plan); return { schema: 1, ok: true, results: plan.items.map(() => ({ status: 0, stdout: "", stderr: "" })) }; };
  runMacGuiSigning({ ...w.options, kind: "codesign", commands: [codesign(a), codesign(b)], request });
  assert.equal(plans.length, 1);
  assert.deepEqual(plans[0].items.map((item) => item.path), [a, b]);
});

test("a failed agent codesign leaves the original untouched and names it", () => {
  const w = world();
  const exe = path.join(w.external, "tool");
  fs.writeFileSync(exe, "unsigned");
  let staged;
  const request = (plan) => {
    staged = plan.items[0].path;
    fs.writeFileSync(staged, "half written");
    throw Object.assign(new Error(`Codesign failed (exit 1): ${plan.items[0].path}: Operation not permitted`), { code: "MAC_SIGNING_AGENT_JOB_FAILED" });
  };
  assert.throws(() => runMacGuiSigning({ ...w.options, kind: "codesign", commands: [codesign(exe)], request }),
    (error) => error.message === `Codesign failed (exit 1): ${exe}: Operation not permitted`);
  assert.equal(fs.readFileSync(exe, "utf8"), "unsigned");
  assert.ok(!fs.existsSync(staged));
});

test("agent updater signing of an artifact on another disk returns the signature beside it", () => {
  const w = world();
  const artifact = path.join(w.external, "App.app.tar.gz");
  fs.writeFileSync(artifact, "archive");
  // pnpm's layout: the project links to the CLI in its store, where the native package lies beside it.
  const store = path.join(w.external, "project/node_modules/.pnpm/cli@2/node_modules/@tauri-apps");
  const cwd = path.join(w.external, "project/apps/desktop");
  for (const [name, file] of [["cli", "tauri.js"], ["cli-darwin-arm64", "cli.node"]]) {
    fs.mkdirSync(path.join(store, name), { recursive: true });
    fs.writeFileSync(path.join(store, name, file), name);
  }
  fs.mkdirSync(cwd, { recursive: true });
  fs.mkdirSync(path.join(w.external, "project/node_modules/@tauri-apps"));
  fs.symlinkSync(path.join(store, "cli"), path.join(w.external, "project/node_modules/@tauri-apps/cli"), "junction");
  let signer;
  const request = (plan) => {
    w.copyOf(plan.files[0]);
    // The signer runs from the home disk too: an agent that cannot read the project could not start it there.
    signer = plan.cwd;
    w.copyOf(signer);
    assert.equal(fs.readFileSync(path.join(signer, "node_modules/.bin/tauri"), "utf8"), "cli");
    assert.equal(fs.readFileSync(path.join(signer, "node_modules/@tauri-apps/cli-darwin-arm64/cli.node"), "utf8"), "cli-darwin-arm64");
    fs.writeFileSync(`${plan.files[0]}.sig`, "signature");
    return { schema: 1, ok: true, results: [{ status: 0, stdout: "", stderr: "" }] };
  };
  runMacGuiSigning({ ...w.options, cwd, kind: "updater", files: [artifact], request });
  assert.equal(fs.readFileSync(`${artifact}.sig`, "utf8"), "signature");
  assert.equal(fs.readFileSync(artifact, "utf8"), "archive");
  assert.ok(!fs.existsSync(signer), "the signer's copy is removed");
});

test("agent updater signing from a project on another disk without the Tauri CLI says so before asking the agent", () => {
  const w = world();
  const artifact = path.join(w.external, "App.app.tar.gz");
  fs.writeFileSync(artifact, "archive");
  assert.throws(() => runMacGuiSigning({ ...w.options, cwd: w.external, kind: "updater", files: [artifact], request: () => assert.fail("no request") }),
    { code: "MAC_SIGNING_AGENT_STAGING", message: /needs @tauri-apps\/cli/ });
});

test("agent stapling of an app on another disk staples a copy, moves it back and reports the original", () => {
  const w = world();
  const app = path.join(w.external, "Pulse.app");
  fs.mkdirSync(path.join(app, "Contents"), { recursive: true });
  const request = (plan) => {
    w.copyOf(plan.path);
    fs.writeFileSync(path.join(plan.path, "Contents/CodeResources"), "ticket");
    const file = fs.realpathSync.native(plan.path);
    return { schema: 1, ok: true, id: "11111111-2222-3333-4444-555555555555", notarization: { id: null, status: "Unknown", logSummary: null },
      steps: [{ step: "validate", file, exitCode: 0 }], stapling: [{ file, alreadyStapled: false, validated: true }] };
  };
  const report = runMacGuiNotarization({ ...w.options, kind: "staple", file: app, request, run: (command, args) => {
    if (command === "/bin/launchctl") return { status: 0, stdout: "Aqua\n", stderr: "" };
    return w.run(command, args);
  } });
  assert.equal(fs.readFileSync(path.join(app, "Contents/CodeResources"), "utf8"), "ticket");
  assert.equal(report.stapling[0].file, fs.realpathSync.native(app));
  assert.equal(report.steps[0].file, fs.realpathSync.native(app));
});

test("a bundle's main executable is copied with its bundle; other code alone", () => {
  assert.equal(bundleOwning("/v/Pulse.app/Contents/Helpers/Hub.app/Contents/MacOS/pulse-hub"), "/v/Pulse.app/Contents/Helpers/Hub.app");
  assert.equal(bundleOwning("/v/A.app/Contents/Frameworks/Kit.framework/Versions/A/Kit"), "/v/A.app/Contents/Frameworks/Kit.framework");
  assert.equal(bundleOwning("/v/Pulse.app/Contents/Helpers/pulse"), "/v/Pulse.app/Contents/Helpers/pulse");
  assert.equal(bundleOwning("/v/A.app/Contents/Frameworks/libx.dylib"), "/v/A.app/Contents/Frameworks/libx.dylib");
  assert.equal(bundleOwning("/v/tools/MacOS/tool"), "/v/tools/MacOS/tool");
});

test("entitlements on another disk reach the agent as a private copy", () => {
  const w = world();
  const tool = path.join(w.home, "tool");
  const entitlements = path.join(w.external, "entitlements.plist");
  fs.writeFileSync(tool, "x");
  fs.writeFileSync(entitlements, "<plist>e</plist>");
  w.options.allowedRoots = [w.root];
  const request = (plan) => {
    const copy = plan.items[0].entitlements;
    assert.notEqual(copy, entitlements);
    assert.ok(plan.allowedRoots.some((root) => copy.startsWith(root)));
    assert.equal(fs.readFileSync(copy, "utf8"), "<plist>e</plist>");
    return { schema: 1, ok: true, results: [{ status: 0, stdout: "", stderr: "" }] };
  };
  runMacGuiSigning({ ...w.options, kind: "codesign", commands: [["--force", "--sign", IDENTITY, "--entitlements", entitlements, tool]], request });
});

test("a TMPDIR on the other disk is passed over for a signing root on the home disk", () => {
  const w = world();
  const exe = path.join(w.external, "tool");
  fs.writeFileSync(exe, "unsigned");
  const variable = process.platform === "win32" ? "TEMP" : "TMPDIR";
  const saved = process.env[variable];
  process.env[variable] = w.external;
  try {
    let staged;
    const request = (plan) => { staged = plan.items[0].path; fs.writeFileSync(staged, "signed"); return { schema: 1, ok: true, results: [{ status: 0, stdout: "", stderr: "" }] }; };
    runMacGuiSigning({ ...w.options, allowedRoots: [w.external, w.home], kind: "codesign", commands: [codesign(exe)], request });
    assert.ok(staged.startsWith(path.join(w.home, "rk-sign-")), `copy went to ${staged}`);
    assert.equal(fs.readFileSync(exe, "utf8"), "signed");
  } finally { if (saved === undefined) delete process.env[variable]; else process.env[variable] = saved; }
});

test("a failed swap-back of a bundle on another disk restores the original and leaves no swap folders", () => {
  const w = world();
  const app = path.join(w.external, "Hub.app");
  fs.mkdirSync(path.join(app, "Contents/MacOS"), { recursive: true });
  fs.writeFileSync(path.join(app, "Contents/MacOS/hub"), "unsigned");
  let renames = 0;
  const io = { ...w.io, renameSync(from, to) {
    if (++renames === 2) throw new Error("injected rename failure");
    return fs.renameSync(from, to);
  } };
  const request = (plan) => {
    fs.writeFileSync(path.join(plan.items[0].path, "Contents/MacOS/hub"), "signed");
    return { schema: 1, ok: true, results: [{ status: 0, stdout: "", stderr: "" }] };
  };
  assert.throws(() => runMacGuiSigning({ ...w.options, io, kind: "codesign", commands: [codesign(app)], request }),
    (error) => error.code === "MAC_SIGNING_AGENT_STAGING");
  assert.equal(renames, 3, "the swap-back restored the original after the failed second rename");
  assert.equal(fs.readFileSync(path.join(app, "Contents/MacOS/hub"), "utf8"), "unsigned");
  assert.deepEqual(fs.readdirSync(w.external), ["Hub.app"], "no .rk-unsigned-* or .rk-signed-* siblings");
});

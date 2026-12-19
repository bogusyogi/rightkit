// What the independent review of the two halves found (19 Dec 2026), each pinned by a test that fails if it comes back.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { gateAdmissionRecord } from "./gate-release-admission.mjs";
import { MIN_GATE_FOR_STORED_APP, RESUME_REFUSED } from "./sign-half.mjs";
import { chokeEnvironment, pathWithoutToolchains, spawnRefusal } from "./spawn-choke.mjs";
import { STORED_APP_NEXT, StoredAppError, assertLinksStayInside, selectStoredApp } from "./stored-app-input.mjs";

const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8");
const DIGEST = "a".repeat(64);
const stored = (files) => ({ ok: true, early: false, problems: [], steps: [{ workspace: "app", step: "build:2", kind: null, folder: "/gate/artifacts/k", files }] });

test("a resumed run never reaches the sign half or the build half: both entries refuse --resume-from before anything is signed", () => {
  const build = read("./build-release.mjs");
  const worker = read("./release.mjs");
  const half = build.slice(build.indexOf("function enterHalf("), build.indexOf("\n}\n", build.indexOf("function enterHalf(")));
  assert.equal((half.match(/if \(resumeFrom\) fail\(RESUME_REFUSED\);/g) ?? []).length, 2, "build-app and package both refuse");
  assert.ok(half.indexOf("if (resumeFrom) fail(RESUME_REFUSED);", half.indexOf("if (!isRecipeTarget(platform, raw)) return;")) < half.indexOf("signOnly = true;"), "package refuses before it becomes the sign half");
  assert.match(worker, /if \(\(signStored \|\| opts\.buildApp\) && opts\.resumeFrom\) fail\(RESUME_REFUSED\);/);
  assert.ok(worker.indexOf("opts.resumeFrom) fail(RESUME_REFUSED)") < worker.indexOf("config = await importReleaseConfig(configPath)"), "the worker refuses before it loads the app's config");
  assert.match(RESUME_REFUSED, /always starts from the unsigned app the gate stored/);
});

test("the app's release config is imported with the compiler rule already on, at every place build-release imports it", () => {
  const build = read("./build-release.mjs");
  assert.equal((build.match(/importReleaseConfig\(configPath/g) ?? []).length, 1, "one import, inside loadReleaseConfig");
  assert.match(build, /const lift = buildApp \|\| signOnly \|\| spawnChokeActive\(\) \? null : installSpawnChoke\(\{ allowList: false \}\);\n\s+try \{ return await importReleaseConfig\(configPath, [^\n]*\} finally \{ lift\?\.\(\); \}/);
  assert.equal((build.match(/await loadReleaseConfig\(commit\)/g) ?? []).length, 3);
});

test("the worker does not trust its receipt: it asks the gate again, and it does not build a split target by hand", () => {
  const worker = read("./release.mjs");
  assert.match(worker, /if \(receipt\.commit !== commit\) throw new Error\(/);
  assert.match(worker, /const again = selectStoredApp\(readGateStored\(\{ commit, to: "build", /);
  assert.match(worker, /const drift = compareDigests\(listed, receipt\.expected\);\n\s+if \(!digestsAgree\(drift\)\) throw new Error\(/);
  assert.match(worker, /else if \(!opts\.buildApp && !opts\.dryRun && isRecipeTarget\(opts\.platform, config\.targets\?\.\[opts\.platform\]\)\) fail\(/);
});

test("quotes and backslashes do not hide a compiler from the spawn rule, and build drivers are refused by name", () => {
  for (const line of ['c""argo build --release', "c''argo build", "car\\go build", 'env "cargo" build', "cd x && 'rustc' main.rs"]) {
    assert.match(spawnRefusal({ program: "sh", args: ["-c", line] }) ?? "", /is a compiler/, line);
  }
  for (const program of ["clang", "cc", "gcc", "make", "cmake", "ninja", "zig", "rustup", "msbuild", "cl.exe"]) {
    assert.match(spawnRefusal({ program, args: ["x"] }) ?? "", /is a compiler/, program);
    assert.match(spawnRefusal({ program: "xcrun", args: [program, "x"] }) ?? "", /is a compiler/, `xcrun ${program}`);
  }
  assert.equal(spawnRefusal({ program: "xcrun", args: ["notarytool", "submit", "App.dmg"] }), null);
  assert.equal(spawnRefusal({ program: "codesign", args: ["--sign", "Developer ID", "App.app"] }), null);
});

test("the sign half's PATH names no Rust toolchain folder", () => {
  assert.equal(pathWithoutToolchains("/usr/bin:/Users/a/.cargo/bin:/Users/a/.rustup/toolchains/stable/bin:/opt/homebrew/bin", ":"), "/usr/bin:/opt/homebrew/bin");
  assert.equal(pathWithoutToolchains("C:\\Windows;C:\\Users\\a\\.cargo\\bin\\;C:\\tools", ";"), "C:\\Windows;C:\\tools");
  const env = chokeEnvironment({ PATH: "/usr/bin:/Users/a/.cargo/bin", NODE_OPTIONS: "" }, ":");
  assert.equal(env.PATH, "/usr/bin");
  assert.equal(chokeEnvironment({ Path: "C:\\x;C:\\Users\\a\\.cargo\\bin" }, ";").Path, "C:\\x");
});

test("a stored link that leaves the app is refused; one that stays inside is taken", () => {
  const base = { "app/unsigned-app.json": DIGEST, "app/X.app/Contents/MacOS/x": DIGEST };
  assert.equal(selectStoredApp(stored({ ...base, "app/X.app/Contents/Frameworks/F.framework/Versions/Current": "link to A" }), { commit: "c" }).step, "build:2");
  for (const target of ["/etc/hosts", "../../../../../outside", "../../../../../../etc", "C:\\Windows"]) {
    assert.throws(() => selectStoredApp(stored({ ...base, "app/X.app/Contents/Frameworks/escape": `link to ${target}` }), { commit: "c" }),
      (error) => error instanceof StoredAppError && /keeps a link that leaves the app/.test(error.message), target);
  }
});

test("with no stored unsigned app the refusal names the gate version that stores one", () => {
  assert.equal(MIN_GATE_FOR_STORED_APP, "0.6.7");
  assert.match(STORED_APP_NEXT, /gate 0\.6\.7 or later/);
  assert.throws(() => selectStoredApp(stored({ "release/app.exe": DIGEST }), { commit: "c" }), (error) => /gate 0\.6\.7 or later/.test(error.message));
});

test("a target not split yet keeps its commit-qualified record; the sign half seals only with producer", () => {
  const reply = { ok: true, entries: [], workspaces: ["app"], digests: {}, reply: { to: "build", workspaces: { app: { stored: [], not_stored: [] } } } };
  assert.equal(gateAdmissionRecord({ commit: "c".repeat(40), stored: reply, to: "compile", allowEmptyOutputs: true })?.binding, "commit-qualified");
  const withFile = { ...reply, entries: [{ workspace: "app", step: "build:2", rel: "app/unsigned-app.json", digest: DIGEST }] };
  assert.equal(gateAdmissionRecord({ commit: "c".repeat(40), stored: withFile, to: "compile", allowEmptyOutputs: true })?.binding, "producer");
  assert.match(read("./build-release.mjs"), /if \(signOnly && gateAdmission\?\.binding !== "producer"\) fail\(/);
});

test("a Windows path to a compiler is still read as that compiler, and short names are refused only where a program is named", () => {
  for (const line of ["C:\\Users\\a\\.cargo\\bin\\cargo.exe build", "\"C:\\Program Files\\LLVM\\bin\\clang.exe\" x.c", "call C:\\tools\\rustc.exe main.rs"]) {
    assert.match(spawnRefusal({ program: "cmd", args: ["/d", "/s", "/c", line] }) ?? "", /is a compiler/, line);
  }
  assert.match(spawnRefusal({ program: "C:\\Users\\a\\.cargo\\bin\\cargo.exe", args: ["build"] }) ?? "", /cargo is a compiler/);
  assert.match(spawnRefusal({ program: "sh", args: ["-c", "/usr/local/bin/car\\go check"] }) ?? "", /cargo is a compiler/);
  assert.match(spawnRefusal({ program: "c\\argo", args: ["check"], shell: true, line: "c\\argo check" }, { allowList: false }) ?? "", /cargo is a compiler/);
  // A short name later in a chain is still a program named.
  for (const line of ["cd x && make", "cd a && ls && make -j8", "true; cc a.c", "ls | (gmake all)"]) {
    assert.match(spawnRefusal({ program: "sh", args: ["-c", line] }) ?? "", /is a compiler/, line);
    const [program, ...rest] = line.split(" ");
    assert.match(spawnRefusal({ program, args: rest, shell: true, line }, { allowList: false }) ?? "", /is a compiler/, `exec ${line}`);
  }
  assert.match(spawnRefusal({ program: "cmd", args: ["/d", "/s", "/c", "cd /d C:\\x && cl a.c"] }) ?? "", /cl is a compiler/);
  assert.match(spawnRefusal({ program: "pnpm", args: ["exec", "make"] }) ?? "", /make is a compiler/);
  // A folder or a script that only shares the name is not a program named.
  assert.equal(spawnRefusal({ program: "sh", args: ["-c", "cd make && ls"] }), null);
  assert.equal(spawnRefusal({ program: "pnpm", args: ["run", "make"] }), null);
  // /CL, CC=... and a word that is only an argument are values, not programs.
  assert.equal(spawnRefusal({ program: "signtool", args: ["sign", "/fd", "SHA256", "/CL", "App.exe"] }), null);
  assert.equal(spawnRefusal({ program: "pnpm", args: ["exec", "tauri", "bundle", "--bundles", "nsis", "--", "CC"] }), null);
  assert.equal(spawnRefusal({ program: "env", args: ["CC=x", "codesign", "--verify", "App.app"] }, { allowList: false }), null);
  for (const program of ["cc", "c++", "cl", "make", "gmake"]) {
    assert.match(spawnRefusal({ program, args: [] }) ?? "", /is a compiler/, program);
    assert.match(spawnRefusal({ program: "sh", args: ["-c", `${program} all`] }) ?? "", /is a compiler/, `sh -c ${program}`);
    assert.match(spawnRefusal({ program: "env", args: ["A=1", program] }) ?? "", /is a compiler/, `env ${program}`);
  }
});

test("the worker run by hand on a split target refuses before any phase, with or without --resume-from", () => {
  const worker = read("./release.mjs");
  const guard = worker.indexOf("if (!opts.doctor && !opts.dryRun && !opts.buildApp && !signStored && isRecipeTarget(opts.platform, config.targets?.[opts.platform])) {");
  assert.ok(guard > worker.indexOf("config = await importReleaseConfig(configPath)") && guard < worker.indexOf("const runMacPhase ="), "the refusal sits after the config is read and before the phases are decided");
});

test("a stored link is judged by where it really ends: through another link and out of the app is refused", () => {
  const workDir = path.resolve("/work");
  const copy = path.join(workDir, "app");
  // The file system of the verified copy, as real paths: `up` is a link to the app folder itself; everything else is where it is.
  const real = (links, missing = []) => (file) => {
    const rel = path.relative(workDir, file).replaceAll("\\", "/");
    if (missing.includes(rel)) throw Object.assign(new Error("gone"), { code: "ENOENT" });
    return rel in links ? path.resolve(workDir, links[rel]) : file;
  };
  const framework = { "app/unsigned-app.json": DIGEST, "app/F.framework/Versions/Current": "link to A", "app/F.framework/F": "link to Versions/Current/F" };
  assert.doesNotThrow(() => assertLinksStayInside(framework, { workDir, copy, resolve: real({ "app/F.framework/Versions/Current": "app/F.framework/Versions/A" }) }), "a framework's link through a link stays inside");
  // up -> . and esc -> up/.. both read as inside by their text (selectStoredApp takes them); followed, esc is the folder above the app.
  const escape = { ...framework, "app/up": "link to .", "app/esc": "link to up/.." };
  assert.equal(selectStoredApp(stored(escape), { commit: "c" }).step, "build:2");
  assert.throws(() => assertLinksStayInside(escape, { workDir, copy, resolve: real({ "app/F.framework/Versions/Current": "app/F.framework/Versions/A", "app/up": "app" }) }),
    (error) => error instanceof StoredAppError && /app\/esc leads outside the app/.test(error.message));
  // A link whose end does not exist is judged by the last folder that does: inside stays, outside is refused.
  assert.doesNotThrow(() => assertLinksStayInside({ "app/X.app/Contents/link": "link to Versions/A/Demo" }, { workDir, copy, resolve: real({}, ["app/X.app/Contents/Versions"]) }));
  assert.throws(() => assertLinksStayInside({ "app/up": "link to .", "app/esc": "link to up/../missing/x" }, { workDir, copy, resolve: real({ "app/up": "app" }, ["missing"]) }),
    (error) => /app\/esc leads outside the app/.test(error.message));
  assert.match(read("./stored-app-input.mjs"), /assertLinksStayInside\(selected\.files, \{ workDir, copy, resolve: \(file\) => fsImpl\.realpathSync\(file\) \}\);\n\s+return copy;/, "the copy is checked with the real file system before it is returned");
});

test("the sign half reuses only a seal bound to the gate's stored files", () => {
  assert.match(read("./build-release.mjs"), /if \(signOnly && sealedManifest\.gateAdmission\?\.binding !== "producer"\) fail\(/);
});

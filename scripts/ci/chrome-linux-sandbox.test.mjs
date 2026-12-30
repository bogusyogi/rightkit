import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { downloadUrl, pinFor, shellPinFor } from "./provision-chrome.mjs";
import { PROFILE_PATH, profileCommands, profileText, provisionLinuxSandbox, validateContext, validateInstall } from "./chrome-linux-sandbox.mjs";

const sha256 = "a".repeat(64);
const pins = () => ({ version: "1.2.3.4", platforms: { linux64: { sha256 } } });
const marker = () => ({ version: "1.2.3.4", platform: "linux64", files: [{ kind: "chrome", url: downloadUrl("1.2.3.4", "linux64"), sha256 }] });
const fixture = () => ({
  platform: "linux", arch: "x64",
  event: { repository: { full_name: "bogusyogi/rightkit", private: false, default_branch: "main" } },
  env: {
    GITHUB_ACTIONS: "true", RUNNER_ENVIRONMENT: "github-hosted", RUNNER_OS: "Linux", RUNNER_ARCH: "X64",
    GITHUB_REPOSITORY: "bogusyogi/rightkit", GITHUB_REF: "refs/heads/main", GITHUB_EVENT_NAME: "workflow_dispatch",
    GITHUB_WORKFLOW_REF: "bogusyogi/rightkit/.github/workflows/publish.yml@refs/heads/main", GITHUB_SHA: "a".repeat(40),
    RUNNER_TEMP: "/home/runner/work/_temp",
    RIGHTKIT_CHROME_FOR_TESTING_ROOT: "/home/runner/work/_temp/chrome-for-testing",
    RIGHTKIT_CHROME_FOR_TESTING: "/home/runner/work/_temp/chrome-for-testing/current/chrome-linux64/chrome",
  },
});

test("only hosted Linux main public qualification & diagnostic identities qualify", () => {
  assert.equal(validateContext(fixture()).executable, fixture().env.RIGHTKIT_CHROME_FOR_TESTING);
  const diagnostic = fixture();
  diagnostic.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/chrome-native-diagnostic.yml@refs/heads/main";
  diagnostic.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT = "/home/runner/work/_temp/rightkit-chrome-managed";
  diagnostic.env.RIGHTKIT_CHROME_FOR_TESTING = `${diagnostic.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT}/current/chrome-linux64/chrome`;
  assert.equal(validateContext(diagnostic).root, diagnostic.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT);
  for (const [key, value] of Object.entries({
    GITHUB_ACTIONS: "false", RUNNER_ENVIRONMENT: "self-hosted", RUNNER_OS: "Windows", RUNNER_ARCH: "ARM64",
    GITHUB_REPOSITORY: "someone/rightkit", GITHUB_REF: "refs/pull/1/merge", GITHUB_EVENT_NAME: "pull_request_target",
    GITHUB_WORKFLOW_REF: "bogusyogi/rightkit/.github/workflows/other.yml@refs/heads/main", GITHUB_SHA: "unbound",
    RUNNER_TEMP: "/home/runner/../temp", RIGHTKIT_CHROME_FOR_TESTING_ROOT: "/tmp/chrome", RIGHTKIT_CHROME_FOR_TESTING: "/usr/bin/google-chrome",
  })) {
    const input = fixture(); input.env[key] = value;
    assert.throws(() => validateContext(input), /refused/, key);
  }
  for (const mutate of [
    (f) => { f.platform = "darwin"; }, (f) => { f.arch = "arm64"; },
    (f) => { f.event.repository.private = true; }, (f) => { delete f.event.repository.private; },
    (f) => { f.event.repository.full_name = "someone/rightkit"; }, (f) => { f.event.repository.default_branch = "topic"; },
  ]) { const input = fixture(); mutate(input); assert.throws(() => validateContext(input), /refused/); }
});

test("each approved workflow accepts only its own provisioner's exact root", () => {
  const publish = fixture();
  assert.equal(validateContext(publish).root, "/home/runner/work/_temp/chrome-for-testing");
  publish.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/chrome-native-diagnostic.yml@refs/heads/main";
  assert.throws(() => validateContext(publish), /exact managed Chrome path/);
  publish.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT = "/home/runner/work/_temp/rightkit-chrome-managed";
  publish.env.RIGHTKIT_CHROME_FOR_TESTING = `${publish.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT}/current/chrome-linux64/chrome`;
  assert.equal(validateContext(publish).root, publish.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT);
  publish.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/publish.yml@refs/heads/main";
  assert.throws(() => validateContext(publish), /exact managed Chrome path/);
});

test("the crate publish installs where an ordinary build of rightkit-browser looks, and nowhere else", () => {
  const crate = fixture();
  crate.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/publish-crate-owner.yml@refs/heads/main";
  assert.throws(() => validateContext(crate), /canonical home/);
  crate.env.HOME = "/home/runner";
  assert.throws(() => validateContext(crate), /exact managed Chrome path/);
  crate.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT = "/home/runner/.local/share/Orthic Labs/shared/chrome-for-testing";
  crate.env.RIGHTKIT_CHROME_FOR_TESTING = `${crate.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT}/current/chrome-linux64/chrome`;
  assert.equal(validateContext(crate).root, crate.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT);
});

test("the compile loop is approved from main only", () => {
  const loop = fixture();
  loop.env.HOME = "/home/runner";
  loop.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT = "/home/runner/.local/share/Orthic Labs/shared/chrome-for-testing";
  loop.env.RIGHTKIT_CHROME_FOR_TESTING = `${loop.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT}/current/chrome-linux64/chrome`;
  for (const name of ["measure-build.yml", "crate-loop.yml"]) {
    loop.env.GITHUB_WORKFLOW_REF = `bogusyogi/rightkit/.github/workflows/${name}@refs/heads/main`;
    assert.equal(validateContext(loop).root, loop.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT);
    loop.env.GITHUB_WORKFLOW_REF = `bogusyogi/rightkit/.github/workflows/${name}@refs/heads/other`;
    assert.throws(() => validateContext(loop), /unapproved workflow identity/);
  }
});

test("provisioner marker must exactly match pinned Linux version, URL & nonempty hash", () => {
  validateInstall(pins(), marker());
  for (const mutate of [
    (m) => { m.version = "2.3.4.5"; }, (m) => { m.platform = "win64"; },
    (m) => { m.files[0].sha256 = "b".repeat(64); }, (m) => { m.files[0].url = "https://example.org/chrome.zip"; },
    (m) => { m.files.push({ ...m.files[0] }); }, (m) => { m.files[0].kind = "headless_shell"; },
  ]) { const recorded = marker(); mutate(recorded); assert.throws(() => validateInstall(pins(), recorded), /does not match/); }
  const unpinned = pins(); unpinned.platforms.linux64.sha256 = "";
  assert.throws(() => validateInstall(unpinned, marker()), /nonempty pinned/);
});

test("profile permits userns for one exact quoted path & escapes pattern syntax", () => {
  assert.equal(profileText("/tmp/Chrome/chrome"), '# Managed by RightKit CI; grants userns only to pinned Chrome\'s exact path.\nprofile rightkit-ci-chrome "/tmp/Chrome/chrome" flags=(unconfined) {\n  userns,\n}\n');
  const metacharacters = '/tmp/a b*?[x]{y}\\"/chrome';
  assert.ok(profileText(metacharacters).includes('"/tmp/a b\\*\\?\\[x\\]\\{y\\}\\\\\\"/chrome"'));
  assert.throws(() => profileText('/tmp/chrome\nuserns,'), /control characters/);
  assert.throws(() => profileText('relative/chrome'), /absolute profile/);
});

test("privileged argv install root-owned profile & load it without shell or global settings", () => {
  assert.deepEqual(profileCommands("/tmp/staging/profile"), [
    ["/usr/bin/sudo", ["-n", "/usr/bin/install", "-T", "-o", "root", "-g", "root", "-m", "0644", "--", "/tmp/staging/profile", PROFILE_PATH]],
    ["/usr/bin/sudo", ["-n", "/usr/sbin/apparmor_parser", "-r", PROFILE_PATH]],
  ]);
});
test("a check that publishes nothing runs from a branch; publishing from that branch, or any other ref, is refused", () => {
  const check = fixture();
  check.env.RIGHTKIT_CHECK_ONLY = "true";
  check.env.GITHUB_REF = "refs/heads/topic";
  check.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/publish.yml@refs/heads/topic";
  assert.equal(validateContext(check).root, "/home/runner/work/_temp/chrome-for-testing");
  const publish = structuredClone(check);
  publish.env.RIGHTKIT_CHECK_ONLY = "false";
  assert.throws(() => validateContext(publish), /refused/);
  delete publish.env.RIGHTKIT_CHECK_ONLY;
  assert.throws(() => validateContext(publish), /refused/);
  const pull = structuredClone(check);
  pull.env.GITHUB_REF = "refs/pull/1/merge";
  pull.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/publish.yml@refs/pull/1/merge";
  assert.throws(() => validateContext(pull), /refused/);
  const unapproved = structuredClone(check);
  unapproved.env.GITHUB_WORKFLOW_REF = "bogusyogi/rightkit/.github/workflows/other.yml@refs/heads/topic";
  assert.throws(() => validateContext(unapproved), /refused/);
  const onMain = fixture();
  onMain.env.RIGHTKIT_CHECK_ONLY = "true";
  assert.equal(validateContext(onMain).root, "/home/runner/work/_temp/chrome-for-testing");
});

test("a runner temp with a control character is refused by name", () => {
  const input = fixture();
  input.env.RUNNER_TEMP = "/home/runner/\n_temp";
  input.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT = "/home/runner/\n_temp/chrome-for-testing";
  input.env.RIGHTKIT_CHROME_FOR_TESTING = `${input.env.RIGHTKIT_CHROME_FOR_TESTING_ROOT}/current/chrome-linux64/chrome`;
  assert.throws(() => validateContext(input), /control characters in runner temp/);
});

const pinsFile = fileURLToPath(new URL("../../ci/chrome-for-testing.json", import.meta.url));
/** A managed Chrome on disk under a canonical temp folder, with the install record the real pins require, and an approved event. */
function managedChrome({ mode = 0o755, rootIsLink = false } = {}) {
  const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "chrome-sandbox-")));
  const root = path.join(base, "chrome-for-testing");
  const home = rootIsLink ? path.join(base, "elsewhere") : root;
  fs.mkdirSync(path.join(home, "current", "chrome-linux64"), { recursive: true });
  if (rootIsLink) fs.symlinkSync(home, root);
  fs.writeFileSync(path.join(home, "current", "chrome-linux64", "chrome"), "#!/bin/sh\n", { mode });
  const pins = JSON.parse(fs.readFileSync(pinsFile, "utf8"));
  const shell = shellPinFor(pins, "linux64");
  const record = { version: pins.version, platform: "linux64", files: [{ kind: "chrome", ...pinFor(pins, "linux64") }, ...(shell ? [{ kind: "headless_shell", ...shell }] : [])] };
  fs.writeFileSync(path.join(home, "current", "install.json"), JSON.stringify(record));
  const event = path.join(base, "event.json");
  fs.writeFileSync(event, JSON.stringify(fixture().event));
  const executable = path.join(root, "current", "chrome-linux64", "chrome");
  return { base, env: { ...fixture().env, RUNNER_TEMP: base, GITHUB_EVENT_PATH: event, RIGHTKIT_CHROME_FOR_TESTING_ROOT: root, RIGHTKIT_CHROME_FOR_TESTING: executable } };
}

test("the provisioner refuses an identity it does not approve before it writes anything", () => {
  const { base, env } = managedChrome();
  try {
    assert.throws(() => provisionLinuxSandbox({ env, platform: "darwin", arch: "x64", run: () => assert.fail("no command may run") }), /Linux x64 runner required/);
    assert.deepEqual(fs.readdirSync(base).filter((name) => name.startsWith("rightkit-chrome-apparmor-")), []);
  } finally {
    fs.rmSync(base, { recursive: true, force: true });
  }
});

test("a managed Chrome reached through a symlink, or not executable, is refused before any command runs", { skip: process.platform === "win32" && "the provisioner is for Linux runners and reads POSIX paths, links and modes" }, () => {
  for (const options of [{ rootIsLink: true }, { mode: 0o644 }]) {
    const { base, env } = managedChrome(options);
    try {
      const refusal = options.rootIsLink ? /symlink or redirected managed path/ : /managed Chrome must be executable file/;
      assert.throws(() => provisionLinuxSandbox({ env, platform: "linux", arch: "x64", run: () => assert.fail("no command may run") }), refusal);
    } finally {
      fs.rmSync(base, { recursive: true, force: true });
    }
  }
});

test("an approved run whose privileged profile install fails is refused with that exit code, and leaves no temporary profile", { skip: process.platform === "win32" && "the provisioner is for Linux runners and reads POSIX paths, links and modes" }, () => {
  const { base, env } = managedChrome();
  const calls = [];
  try {
    assert.throws(() => provisionLinuxSandbox({ env, platform: "linux", arch: "x64", log: () => {}, run: (command, args) => { calls.push([command, args]); return { status: 1 }; } }), /profile installation failed \(exit 1\)/);
    assert.equal(calls.length, 1);
    assert.equal(calls[0][0], "/usr/bin/sudo");
    assert.deepEqual(calls[0][1].slice(0, 3), ["-n", "/usr/bin/install", "-T"]);
    assert.deepEqual(fs.readdirSync(base).filter((name) => name.startsWith("rightkit-chrome-apparmor-")), []);
  } finally {
    fs.rmSync(base, { recursive: true, force: true });
  }
});

test("the command line takes no arguments: an argument or a missing event is refused with exit code 1 and no stdout", () => {
  const script = fileURLToPath(new URL("./chrome-linux-sandbox.mjs", import.meta.url));
  const extra = spawnSync(process.execPath, [script, "extra"], { encoding: "utf8", env: {} });
  assert.equal(extra.status, 1);
  assert.equal(extra.stdout, "");
  assert.match(extra.stderr, /Chrome Linux sandbox refused: no arguments accepted/);
  const bare = spawnSync(process.execPath, [script], { encoding: "utf8", env: {} });
  assert.equal(bare.status, 1);
  assert.equal(bare.stdout, "");
  assert.match(bare.stderr, /"path" argument must be of type string/);
});

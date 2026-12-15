import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.dirname(fileURLToPath(import.meta.url));
const hash = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const target = process.env.GATE_TARGET_DIR;
const suffix = process.platform === "win32" ? ".exe" : "";
const event = (kind, extra = {}) => {
  assert.ok(path.isAbsolute(process.env.CI_ONLY_EVENTS ?? ""), "missing owned observation path");
  fs.appendFileSync(process.env.CI_ONLY_EVENTS, JSON.stringify({ kind, commit: process.env.GATE_COMMIT,
    workspace: process.env.GATE_WORKSPACE, pid: process.pid, time: Date.now(), ...extra }) + "\n");
};
const run = (program, args, cwd = process.cwd()) => {
  const result = spawnSync(program, args, { cwd, encoding: "utf8", windowsHide: true });
  if (result.error) throw result.error;
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  assert.equal(result.status, 0, `${program} ${args.join(" ")} failed`);
  return result.stdout;
};
const mayBuild = () => {
  event("local-build-entry", { child: process.env.CI_ONLY_CHILD === "1" });
  assert.equal(process.env.CI_ONLY_CHILD, "1", "this fixture deliberately cannot compile in the parent; ci-only must skip local work");
};
const hold = async () => {
  for (const key of ["CI_ONLY_READY", "CI_ONLY_RELEASE", "CI_ONLY_PROBE"]) assert.ok(path.isAbsolute(process.env[key] ?? ""));
  const confirm = (nonce) => {
    const authority = JSON.parse(run(process.env.GATE_EXECUTABLE, ["authorize", "--operation", "compile"]));
    assert.equal(authority.allowed, true, "holder does not own the real compile lane");
    fs.writeFileSync(process.env.CI_ONLY_READY + ".new", JSON.stringify({ nonce, authority, pid: process.pid }));
    fs.renameSync(process.env.CI_ONLY_READY + ".new", process.env.CI_ONLY_READY);
    event("holder-authorized", { nonce, authority });
  };
  let nonce = "initial";
  confirm(nonce);
  for (const until = Date.now() + 30 * 60_000; !fs.existsSync(process.env.CI_ONLY_RELEASE);) {
    assert.ok(Date.now() < until, "fixture holder exhausted its own bound");
    if (fs.existsSync(process.env.CI_ONLY_PROBE)) {
      const next = fs.readFileSync(process.env.CI_ONLY_PROBE, "utf8");
      if (next !== nonce) { nonce = next; confirm(nonce); }
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  event("holder-released");
};

switch (process.argv[2]) {
  case "check": {
    // Presence only: never write a token or include its value in a diagnostic.
    const exposed = ["GH_TOKEN", "GITHUB_TOKEN"].filter((name) => Object.hasOwn(process.env, name));
    event("preflight", { token_exposure: exposed.length !== 0 });
    assert.deepEqual(exposed, [], "dispatch credentials reached an application check");
    const metadata = JSON.parse(fs.readFileSync(path.join(root, "ci-fixture.json"), "utf8"));
    for (const key of ["rightkit_commit", "rustright_commit"]) assert.match(metadata[key], /^[0-9a-f]{40}$/);
    assert.ok(["0", "1"].includes(process.env.CI_ONLY_CHILD), "declare parent or child execution explicitly");
    assert.ok(["0", "1"].includes(process.env.CI_ONLY_HOLD), "declare whether this is the controlled held step");
    break;
  }
  case "rust-build": {
    const forwarded = process.argv.slice(3);
    assert.deepEqual(forwarded, ["--no-run"], "declare the real Cargo test compilation mode");
    const recheck = fs.readFileSync(path.join(root, "ci/recheck.txt"), "utf8").trim();
    assert.ok(["A", "C"].includes(recheck), "unknown declared compatible-recheck input");
    if (process.env.CI_ONLY_HOLD === "1") await hold();
    mayBuild();
    const common = ["--offline", "--locked", "--release", "--message-format=json"];
    const compiled = run("cargo", ["test", ...common, "--bins", ...forwarded]);
    const messages = (text) => text.split(/\r?\n/).filter((line) => line.startsWith("{")).map((line) => JSON.parse(line));
    const artifacts = messages(compiled);
    const tests = artifacts.filter((item) => item.reason === "compiler-artifact" && item.profile?.test === true && item.executable);
    assert.equal(tests.length, 1, "one actual required Rust test program must be produced");
    const built = run("cargo", ["build", ...common]);
    const executable = path.join(target, "required-test" + suffix);
    if (!fs.existsSync(executable) || hash(executable) !== hash(tests[0].executable)) fs.copyFileSync(tests[0].executable, executable);
    const units = [...artifacts, ...messages(built)].filter((item) => item.reason === "compiler-artifact").map((item) => ({
      package_id: item.package_id, target: item.target, profile: item.profile, features: item.features,
      fresh: item.fresh, filenames: item.filenames, executable: item.executable,
    }));
    event("rust-built", { executable: hash(path.join(target, "release", "rk_live" + suffix)), test: hash(executable), recheck, units });
    break;
  }
  case "rust-test": {
    const output = run(path.join(target, "required-test" + suffix), ["--exact", "required_test", "--nocapture"], path.join(root, "native"));
    assert.match(output, /LIVE_REQUIRED_RUST_TEST/);
    assert.match(output, /1 passed; 0 failed/);
    event("rust-tested");
    break;
  }
  case "node-build": {
    mayBuild();
    const { value } = await import(pathToFileURL(path.join(root, "frontend", "app.mjs")));
    assert.equal(value(), "frontend:live");
    fs.mkdirSync(path.join(target, "web"), { recursive: true });
    const product = path.join(target, "web", "app.mjs");
    fs.writeFileSync(product, `export default ${JSON.stringify(value())};\nconsole.log(${JSON.stringify(value())});\n`);
    event("node-built", { digest: hash(product) });
    break;
  }
  case "node-test": {
    assert.equal(run(process.execPath, [path.join(target, "web", "app.mjs")]).trim(), "frontend:live");
    event("node-tested");
    break;
  }
  default:
    throw new Error("unknown live-fixture action");
}

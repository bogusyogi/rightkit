// scripts/run-tests.mjs loads this into every test file (node --import); a test may also import it. HOME, USERPROFILE and
// os.userInfo().homedir all become one scratch home, so nothing in the test process can resolve the account's real home.
// Node child processes get it through NODE_OPTIONS and share the parent's scratch home. It does not cover a child started with
// an environment of its own, nor hard-coded paths.
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import os from "node:os";
import path from "node:path";

let scratch = process.env.RK_TEST_HOME_GUARD;
if (!scratch) {
  // A redirected agent profile in any of these sends host-path resolution back to the real account.
  for (const name of ["TMPDIR", "TEMP", "TMP"]) if (/[\\/]ClaudeProfiles([\\/]|$)/i.test(process.env[name] ?? "")) delete process.env[name];

  scratch = realpathSync(mkdtempSync(path.join(os.tmpdir(), "rk-home-guard-")));
  // The Rust toolchain and cargo's registry stay where they were: both are looked for under HOME.
  const rustup = path.join(os.homedir(), ".rustup");
  if (!process.env.RUSTUP_HOME && existsSync(rustup)) process.env.RUSTUP_HOME = rustup;
  const cargo = path.join(os.homedir(), ".cargo");
  if (!process.env.CARGO_HOME && existsSync(cargo)) process.env.CARGO_HOME = cargo;
  process.env.HOME = process.env.USERPROFILE = scratch;
  for (const [name, folder] of [["LOCALAPPDATA", "Local"], ["APPDATA", "Roaming"]]) {
    if (process.platform !== "win32" && !process.env[name]) continue;
    process.env[name] = path.join(scratch, "AppData", folder);
    mkdirSync(process.env[name], { recursive: true });
  }
  // maintenance: git commit leaves a repack running in the background, which writes into a fixture while its test deletes it (ENOTEMPTY).
  writeFileSync(path.join(scratch, ".gitconfig"), "[maintenance]\n\tauto = false\n[user]\n\tname = test\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n");
  // A test is not a step of the gate that started it. A test about gate steps sets these itself, for its child.
  for (const name of ["GATE_COMMIT", "GATE_WORKSPACE", "GATE_LANE", "GATE_TARGET_DIR", "CARGO_TARGET_DIR"]) delete process.env[name];
  process.env.RK_TEST_HOME_GUARD = scratch;
  process.env.NODE_OPTIONS = `${process.env.NODE_OPTIONS ?? ""} --import ${import.meta.url}`.trim();
  process.on("exit", () => rmSync(scratch, { recursive: true, force: true }));
}
const userInfo = os.userInfo;
// A test that deletes HOME must not fall back to the account's home.
os.homedir = () => process.env.HOME || process.env.USERPROFILE || scratch;
os.userInfo = (...args) => ({ ...userInfo(...args), homedir: scratch });
syncBuiltinESMExports();

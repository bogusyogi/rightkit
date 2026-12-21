// The compiler tripwire for the sign side (`right-release package`, `upload`, `publish-update`). No command line is read or parsed:
// a folder of launchers named after the compilers is put first on PATH, and RUSTC_WRAPPER names one, for this process and every
// process it starts, hook scripts included. A launcher runs compiler-tripwire-stub.mjs, which answers a version or metadata question
// with the real tool and exits 126 for anything that would compile (the same pattern as the gate's own tripwire).
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { compilerPathKey } from "./compiler-tripwire-stub.mjs";

export const TRIPWIRE_EXIT = 126;
export const TRIPWIRE_ENV = "RIGHT_RELEASE_COMPILER_TRIPWIRE";
export const WRAPPER_NAME = "rustc-wrapper";
const STUB = fileURLToPath(new URL("./compiler-tripwire-stub.mjs", import.meta.url));
/** The programs a launcher stands in for, by system. `link` is the MSVC linker; on other systems it is an ordinary tool and is left alone. */
export const tripwireNames = (platform = process.platform) => (platform === "win32"
  ? ["cargo", "rustc", "rustdoc", "cl", "link", WRAPPER_NAME]
  : ["cargo", "rustc", "rustdoc", "swiftc", WRAPPER_NAME]);
const launcherFile = (name, platform) => (platform === "win32" ? `${name}.cmd` : name);
const launcherText = (name, platform, node, stub) => (platform === "win32"
  ? `@echo off\r\n"${node}" "${stub}" ${name} %*\r\nexit /b %errorlevel%\r\n`
  : `#!/bin/sh\nexec "${node}" "${stub}" ${name} "$@"\n`);

/** Whether this environment already carries a tripwire whose folder still exists. */
export const tripwireActive = (env = process.env) => Boolean(env[TRIPWIRE_ENV]) && fs.existsSync(env[TRIPWIRE_ENV]);

/**
 * Make the launcher folder and return the environment that arms it: PATH with the folder first, RUSTC_WRAPPER naming its launcher (so a
 * cargo found any other way still cannot compile), and the folder's own name. `remove` deletes the folder. Nothing else is changed.
 */
export function createCompilerTripwire({ env = process.env, platform = process.platform, tmp = os.tmpdir(), node = process.execPath, stub = STUB } = {}) {
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(tmp), "rk-no-compiler-"));
  for (const name of tripwireNames(platform)) {
    const file = path.join(dir, launcherFile(name, platform));
    fs.writeFileSync(file, launcherText(name, platform, node, stub));
    if (platform !== "win32") fs.chmodSync(file, 0o755);
  }
  const key = compilerPathKey(env, platform);
  const delimiter = platform === "win32" ? ";" : ":";
  return {
    dir,
    env: { [key]: [dir, env[key]].filter(Boolean).join(delimiter), RUSTC_WRAPPER: path.join(dir, launcherFile(WRAPPER_NAME, platform)), [TRIPWIRE_ENV]: dir },
    remove: () => fs.rmSync(dir, { recursive: true, force: true }),
  };
}

/** The three names an armed environment carries, to copy into a child environment built from another base. */
export const tripwireEnvironment = (env = process.env) => (tripwireActive(env)
  ? { [compilerPathKey(env)]: env[compilerPathKey(env)], RUSTC_WRAPPER: env.RUSTC_WRAPPER, [TRIPWIRE_ENV]: env[TRIPWIRE_ENV] }
  : {});

/**
 * Arm the tripwire in this process's own environment, once; children inherit it. Returns the function that disarms it (restores the
 * three names and deletes the folder), which also runs when the process exits.
 */
export function armCompilerTripwire({ env = process.env, platform = process.platform } = {}) {
  if (tripwireActive(env)) return () => {};
  const wire = createCompilerTripwire({ env, platform });
  const before = Object.fromEntries(Object.keys(wire.env).map((key) => [key, env[key]]));
  Object.assign(env, wire.env);
  let armed = true;
  const onExit = () => { if (armed) wire.remove(); };
  const disarm = () => {
    if (!armed) return;
    armed = false;
    process.removeListener("exit", onExit);
    for (const [key, value] of Object.entries(before)) { if (value === undefined) delete env[key]; else env[key] = value; }
    wire.remove();
  };
  process.once("exit", onExit);
  return disarm;
}

/**
 * The tripwire across one `package` run. The app's config is imported before the run knows which half it is, so the tripwire is armed
 * for that import; once the half is decided the decision stands, however often the config is loaded again: `keep` re-arms it for the
 * sign half (after `reset` has cleaned the environment), `drop` takes it away for a target that still builds in the one-command flow.
 */
export function tripwireForRun({ arm = armCompilerTripwire } = {}) {
  let disarm = null;
  let decided = false;
  return {
    beforeDecision() { if (!decided && !disarm) disarm = arm(); },
    keep(reset = () => {}) { decided = true; disarm?.(); reset(); disarm = arm(); },
    drop() { decided = true; disarm?.(); disarm = null; },
    get armed() { return disarm !== null; },
  };
}

// `gate stored` runs nothing: it reads the store, and it keys that read by the toolchain it finds on PATH. With the compiler tripwire's folder first on
// PATH it finds a launcher script instead of rustc, computes another key, and reports nothing stored for a commit that is stored. Ask it with the tripwire taken out.
export function withoutTripwire(env, platform = process.platform) {
  const wire = env[TRIPWIRE_ENV];
  if (!wire) return env;
  const real = (dir) => { try { return fs.realpathSync(dir); } catch { return path.resolve(dir); } };
  const gone = real(wire);
  const out = { ...env };
  delete out[TRIPWIRE_ENV];
  const key = compilerPathKey(out, platform);
  if (key in out) out[key] = String(out[key]).split(platform === "win32" ? ";" : ":").filter((dir) => dir && real(dir) !== gone).join(platform === "win32" ? ";" : ":");
  if (out.RUSTC_WRAPPER && real(path.dirname(out.RUSTC_WRAPPER)) === gone) delete out.RUSTC_WRAPPER;
  return out;
}

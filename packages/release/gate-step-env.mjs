// What a build started by the RustRight gate keeps of the gate's environment (bogusyogi/orthic#36 item 140).
//
// The gate runs every workspace step, the package step included, with its own stand-in as RUSTC_WRAPPER, its own
// CARGO_TARGET_DIR, and the machine's CARGO_HOME when the machine has one (rustright qualification-gate/src/broker.go,
// run.go `stepEnv`). "One cache: the gate's own" (rustright DECISIONS.md, 10 December 2026). `right-release build`,
// `package` and `release` used to put sccache and their own target and Cargo home in the build's environment, or strip
// the wrapper on a broker host; under a gate step they now leave those three names exactly as the gate gave them and
// set no SCCACHE_* name. Outside a gate step nothing here changes what the build gets.
//
// The signal is plain environment: setting GATE_COMMIT and GATE_WORKSPACE by hand only changes which wrapper and
// target a local build uses. It admits nothing.

/** The names a gate step owns. Compared without regard to case, as Windows does. */
export const GATE_STEP_NAMES = Object.freeze(["RUSTC_WRAPPER", "CARGO_TARGET_DIR", "CARGO_HOME"]);

const filled = (value) => typeof value === "string" && value !== "";

/** True inside a step the RustRight gate runs: it sets both names for every workspace step and takes neither from its caller. */
export function underGateStep(env = process.env) {
  return filled(env?.GATE_COMMIT) && filled(env?.GATE_WORKSPACE);
}

/**
 * `env` with the gate's own values for the three names (a name the gate did not give is left out) and no SCCACHE_* name.
 * `given` is the environment this process was started with.
 */
export function gateStepEnvironment(env, given) {
  const next = {};
  for (const [name, value] of Object.entries(env)) {
    const upper = name.toUpperCase();
    if (GATE_STEP_NAMES.includes(upper) || upper.startsWith("SCCACHE_")) continue;
    next[name] = value;
  }
  for (const [name, value] of Object.entries(given)) {
    if (GATE_STEP_NAMES.includes(name.toUpperCase()) && value !== undefined) next[name] = value;
  }
  return next;
}

const BROKER_OWNED = Object.freeze(["CARGO_HOME", "CARGO_TARGET_DIR", "RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_BASEDIRS", "SCCACHE_CACHE_SIZE", "RUSTFLAGS"]);
const SNAPSHOT_GIVEN = Object.freeze(["CARGO_HOME", "RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_BASEDIRS", "SCCACHE_CACHE_SIZE", "SCCACHE_IGNORE_SERVER_IO_ERROR"]);

/**
 * The Rust names of the environment `right-release build` hands its child commands, settled once.
 *
 * `env` is the composed environment (the host's, the cache mode's own names, and the Swift or iOS plan's strip already
 * applied). Outside a gate step this is the rule the build always had: a broker host loses the names the broker owns; a
 * snapshot build off a broker host takes the caller's; a mode other than shared carries no cache owner, and no sccache
 * wrapper when sccache is not installed. Under a gate step the gate's three names then stand, in every cache mode and
 * for the Swift and iOS plans too (an iOS prepare command may run cargo; a SwiftPM build runs none and ignores them).
 * `sccacheInstalled` is asked only outside a gate step: a gate step needs no sccache.
 */
export function settleBuildEnvironment(env, { hostEnv = process.env, brokerTarget = false, splitSource = false, cacheMode, sccacheInstalled = () => false, isAbsolute = () => false } = {}) {
  const next = { ...env };
  const gateStep = underGateStep(hostEnv);
  if (brokerTarget) for (const name of BROKER_OWNED) delete next[name];
  if (splitSource && !brokerTarget) {
    for (const name of SNAPSHOT_GIVEN) {
      if (filled(hostEnv[name])) next[name] = hostEnv[name];
      else delete next[name];
    }
    if (filled(hostEnv.CARGO_TARGET_DIR) && isAbsolute(hostEnv.CARGO_TARGET_DIR)) next.CARGO_TARGET_DIR = hostEnv.CARGO_TARGET_DIR;
  }
  if (cacheMode !== "shared") delete next.RIGHT_RELEASE_CACHE_OWNER;
  if (gateStep) return gateStepEnvironment(next, hostEnv);
  if (cacheMode !== "shared" && !sccacheInstalled()) delete next.RUSTC_WRAPPER;
  return next;
}

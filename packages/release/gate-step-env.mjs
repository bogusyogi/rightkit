// What a build started by the RustRight gate keeps of the gate's environment (bogusyogi/orthic#36 item 140).
//
// The gate runs every workspace step, the package step included, with its own stand-in as RUSTC_WRAPPER, its own
// CARGO_TARGET_DIR, and the machine's CARGO_HOME when the machine has one (rustright qualification-gate/src/broker.go,
// run.go `stepEnv`). "One cache: the gate's own" (rustright DECISIONS.md, 10 December 2026). `right-release build`,
// `package` and `release` used to put sccache and their own target and Cargo home in the build's environment, or strip
// the wrapper on a broker host; under a gate step they now leave those three names exactly as the gate gave them and
// set no SCCACHE_* name. Outside a gate step nothing here changes what the build gets.
//
// The signal is plain environment and is not a security boundary: it grants no access and proves nothing about who
// started the build. Setting GATE_COMMIT and GATE_WORKSPACE by hand makes a local build a gate step at every place
// that asks `underGateStep`. It then keeps its own wrapper, target and Cargo home, requires no sccache, builds in
// legacy cache mode (no shared-cache lease, slot, prune or floors), takes no heavy-work slot and takes no part in the
// machine's old broker. That is a scheduling bypass on the machine of whoever sets the names: the build runs beside
// whatever else is running there, ordered by nothing. It reaches no artifact, key or publication a plain local build
// does not reach.

/** The names a gate step owns. Compared without regard to case, as Windows does. */
export const GATE_STEP_NAMES = Object.freeze(["RUSTC_WRAPPER", "CARGO_TARGET_DIR", "CARGO_HOME"]);

/**
 * What else the gate gives a workspace step, and a build keeps when the gate gave it (rustright broker.go): the job
 * tokens Cargo draws its compilers from, the gate's stand-in as rustdoc (doctests are held to the lease too), the
 * workspace wrapper of a one-pass workspace (without it the package step would not find what the lint step built) and
 * the plain-text setting of the gate's log. The gate does not own these names: one it did not give stays as it is.
 * Only a strip can take them away, and the iOS plan's does; `gateStepEnvironment` puts the gate's back (item 140 (b)).
 */
export const GATE_STEP_KEPT_NAMES = Object.freeze(["CARGO_MAKEFLAGS", "RUSTDOC", "RUSTC_WORKSPACE_WRAPPER", "CARGO_TERM_COLOR"]);

const filled = (value) => typeof value === "string" && value !== "";

/** True inside a step the RustRight gate runs: it sets both names for every workspace step and takes neither from its caller. */
export function underGateStep(env = process.env) {
  return filled(env?.GATE_COMMIT) && filled(env?.GATE_WORKSPACE);
}

/**
 * Whether a build must find sccache before it starts. Shared cache mode compiles through sccache; a gate step compiles
 * behind the gate's stand-in in every mode, so it asks for none (item 140: "require no sccache, in every cache mode").
 * Every place that refuses a build for want of sccache asks this.
 */
export function sccacheRequired(cacheMode, env = process.env) {
  return cacheMode === "shared" && !underGateStep(env);
}

/**
 * `env` with the gate's own values for the three names (a name the gate did not give is left out), no SCCACHE_* name,
 * and the kept names as the gate gave them. `given` is the environment this process was started with.
 */
export function gateStepEnvironment(env, given) {
  const next = {};
  for (const [name, value] of Object.entries(env)) {
    const upper = name.toUpperCase();
    if (GATE_STEP_NAMES.includes(upper) || upper.startsWith("SCCACHE_")) continue;
    next[name] = value;
  }
  for (const [name, value] of Object.entries(given)) {
    const upper = name.toUpperCase();
    if (GATE_STEP_NAMES.includes(upper) && value !== undefined) next[name] = value;
    else if (GATE_STEP_KEPT_NAMES.includes(upper) && filled(value)) next[name] = value;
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

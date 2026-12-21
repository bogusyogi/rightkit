#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
// What a tripwire launcher runs (compiler-tripwire.mjs): `node compiler-tripwire-stub.mjs <name> <the arguments the caller gave>`.
// A version or metadata question goes to the real tool; anything else is a compile, and exits 126 with one line saying why.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const EXIT = 126;
const ENV = "RIGHT_RELEASE_COMPILER_TRIPWIRE";
const CARGO_QUESTIONS = new Set(["metadata", "tree", "--version", "-V", "-vV", "locate-project", "pkgid"]);

// rustc options that take the next argument as their value: that value is never read as a question or as an input file.
const RUSTC_VALUE_FLAGS = new Set(["--print", "--crate-name", "--crate-type", "--edition", "--emit", "--target", "--cfg", "--check-cfg", "--cap-lints", "--color", "--error-format", "--json", "--extern", "--sysroot", "--out-dir", "--explain", "--remap-path-prefix", "--env-set", "-C", "-Z", "-L", "-l", "-o", "-A", "-W", "-D", "-F"]);
/**
 * rustc asked only about itself or its target: -vV, --version, or --print with no crate (Cargo's probe names the crate ___ and reads
 * stdin). An input file, an output (-o, --out-dir) or a link question makes it a compile, wherever a question word also appears.
 */
export function rustcQuestion(args) {
  let question = false;
  let crate = "";
  let compiles = false;
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    const value = RUSTC_VALUE_FLAGS.has(arg) ? args[index + 1] : undefined;
    const printed = arg === "--print" ? value : arg.startsWith("--print=") ? arg.slice("--print=".length) : null;
    if (arg === "--crate-name") crate = value ?? "";
    else if (arg.startsWith("--crate-name=")) crate = arg.slice("--crate-name=".length);
    else if (arg === "-o" || arg === "--out-dir" || arg.startsWith("--out-dir=") || (arg.startsWith("-o") && !arg.startsWith("--") && arg.length > 2)) compiles = true;
    else if (arg === "-vV" || arg === "-V" || arg === "--version") question = true;
    else if (printed !== null) { if (printed === "link-args" || printed === "native-static-libs") compiles = true; else question = true; }
    else if (!arg.startsWith("-")) compiles = true;
    if (value !== undefined) index += 1;
  }
  return question && !compiles && (crate === "" || crate === "___");
}

/** What to do for a launcher called as `name` with `args`: { pass: true, tool, args } to answer with the real tool, or { pass: false }. */
export function tripwireDecision(name, args) {
  if (name === "rustc-wrapper") return args.length > 1 && rustcQuestion(args.slice(1)) ? { pass: true, program: args[0], args: args.slice(1) } : { pass: false };
  if (name === "rustc") return rustcQuestion(args) ? { pass: true, tool: "rustc", args } : { pass: false };
  if (name === "cargo") {
    const rest = args[0]?.startsWith("+") ? args.slice(1) : args;
    return CARGO_QUESTIONS.has(rest[0]) ? { pass: true, tool: "cargo", args } : { pass: false };
  }
  return { pass: false };
}

/** Whether a file is a tripwire launcher: a short script that runs this stub. The gate strips the folder's environment name from the
 * children it starts, so the file itself is the only evidence a launcher can rely on to avoid starting itself without end. */
export function isLauncher(file) {
  try {
    const fd = fs.openSync(file, "r");
    try {
      const buffer = Buffer.alloc(1024);
      const read = fs.readSync(fd, buffer, 0, buffer.length, 0);
      return buffer.toString("latin1", 0, read).includes("compiler-tripwire-stub");
    } finally { fs.closeSync(fd); }
  } catch { return false; }
}

// On Windows node:child_process sorts environment keys and passes only the
// first spelling of each case-insensitive name. Use the same PATH at both ends.
export function compilerPathKey(env, platform = process.platform) {
  if (platform !== "win32") return "PATH";
  return Object.keys(env).filter((k) => k.toUpperCase() === "PATH").sort()[0] ?? "PATH";
}

/** The first program of that name on PATH that is neither in the tripwire folder nor a tripwire launcher. */
export function realTool(name, { env = process.env, platform = process.platform, exists = fs.existsSync, launcher = isLauncher, real = (dir) => { try { return fs.realpathSync(dir); } catch { return path.resolve(dir); } } } = {}) {
  const wire = env[ENV] ? real(env[ENV]) : null;
  const key = compilerPathKey(env, platform);
  const suffixes = platform === "win32" ? [".exe", ".cmd", ".bat"] : [""];
  for (const dir of String(env[key] ?? "").split(platform === "win32" ? ";" : ":")) {
    if (!dir || (wire && real(dir) === wire)) continue;
    for (const suffix of suffixes) { const file = path.join(dir, `${name}${suffix}`); if (exists(file) && !launcher(file)) return file; }
  }
  return null;
}

export function main(argv = process.argv.slice(2), { env = process.env, platform = process.platform, run = spawnSync, err = (line) => console.error(line) } = {}) {
  const [name = "", ...args] = argv;
  const decision = tripwireDecision(name, args);
  const program = decision.pass ? decision.program ?? realTool(decision.tool, { env, platform }) : null;
  if (!program) {
    const shown = name === "rustc-wrapper" ? "rustc" : name;
    err(`right-release: ${shown} was started while signing or uploading (${[shown, ...args].slice(0, 4).join(" ")}). Nothing compiles here: the build is the gate's \`right-release build-app\` step, and \`right-release package\` signs what the gate stored. Exit ${EXIT}.`);
    return EXIT;
  }
  const result = run(program, decision.args, { stdio: "inherit", env, windowsHide: true, shell: platform === "win32" && /\.(cmd|bat)$/i.test(program) });
  if (result.error) { err(`right-release: ${program} could not be started (${result.error.code ?? result.error.message})`); return EXIT; }
  return result.status ?? EXIT;
}

if (invokedDirectly(import.meta.url)) process.exit(main());

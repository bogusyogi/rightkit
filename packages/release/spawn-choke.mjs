// The one spawn choke point of `right-release package` (OD-10: right-release never invokes compilers).
//
// `package` is the sign half: it signs, notarizes, staples, makes the DMG or runs `tauri bundle` and seals what the gate stored.
// Every external program that process (and every right-release script it starts) launches goes through assertSpawnAllowed:
//   1. a compiler is refused by name (cargo, rustc, xcodebuild, swiftc, `tauri build`/`tauri dev`, `swift build`, `go build`),
//      also when it sits behind a wrapper (pnpm exec ..., sh -c ..., xcrun ..., cmd /c ...);
//   2. a program that is not on PACKAGE_ALLOWLIST is refused.
// The check is installed into node:child_process itself (the way spawn-ledger.mjs wraps it), so a module that imports spawn,
// execFile, exec or fork directly cannot step round it. Children that are node processes install it again through
// NODE_OPTIONS (spawn-choke-preload.mjs); a node process that is not a right-release script (pnpm, the tauri CLI) gets the
// compiler rule only, because its own internal programs are not ours to list.
import childProcess from "node:child_process";
import module from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { promisify } from "node:util";
import { unwrapCmdShim } from "./spawn-ledger.mjs";

export const CHOKE_ENV = "RIGHT_RELEASE_NO_COMPILER";
export const SPAWN_REFUSED = "RK_SPAWN_REFUSED";
export const NEW_FLOW = "the build is the gate's `right-release build-app` step (run `gate build`); `right-release package` only signs what the gate stored";

export class SpawnRefusedError extends Error {
  constructor(message) { super(message); this.name = "SpawnRefusedError"; this.code = SPAWN_REFUSED; }
}

export const REFUSED_COMPILERS = Object.freeze(["cargo", "rustc", "rustup", "xcodebuild", "swiftc", "cargo-tauri", "clang", "clang++", "gcc", "g++", "msbuild", "cmake", "ninja", "zig"]);
// Short names that are also ordinary argument values (/CL, CC=..., a script called make): refused where a program is named (the
// program itself, or the command a wrapper runs), not anywhere in an argument list.
export const REFUSED_AS_COMMAND = Object.freeze(["cc", "c++", "cl", "make", "gmake"]);
const isFlag = (token) => token.startsWith("-") || /^\/[a-z?]{1,3}$/i.test(token) || /^[A-Za-z_][A-Za-z0-9_]*=/.test(token);
// Programs that run another program named in their arguments: the arguments are searched for a compiler too.
const WRAPPERS = new Set(["pnpm", "npm", "npx", "yarn", "corepack", "sh", "bash", "zsh", "cmd", "powershell", "pwsh", "env", "xcrun", "arch", "time", "nice", "sudo", "start"]);
const SHELLS = new Set(["sh", "bash", "zsh", "cmd", "powershell", "pwsh"]);

// What the sign half may start. Signing, notarization, disk images, `tauri bundle` (via pnpm), the NSIS and MSIX tools, archives,
// git and gate, and the node/pnpm that run right-release's own scripts. No compiler is on it and none can be added without
// changing this list and its test.
export const PACKAGE_ALLOWLIST = Object.freeze([
  "node", "pnpm", "corepack", "git", "gate",
  "sh", "bash", "cmd", "powershell", "pwsh", "where", "which", "uname", "sw_vers",
  "ps", "pgrep", "pkill", "kill", "taskkill", "tasklist", "lsof", "df", "du", "sleep", "chmod", "ls", "cp", "mv", "rm", "mkdir", "cat", "file", "stat", "shasum", "openssl", "defaults", "mdfind", "ioreg", "caffeinate", "whoami", "id", "date",
  "codesign", "security", "xcrun", "notarytool", "stapler", "spctl", "hdiutil", "diskutil", "ditto", "tar", "plutil", "PlistBuddy", "xattr", "lipo", "otool", "launchctl", "osascript", "open", "lsregister", "mdutil",
  "tauri", "makensis", "signtool", "azuresigntool", "makeappx", "makepri", "certutil", "reg", "wevtutil", "schtasks",
  "gh",
].map((name) => name.toLowerCase()));

const STRIP = /\.(?:exe|cmd|bat|com|ps1)$/i;
export const programName = (value) => path.win32.basename(String(value ?? "")).replace(STRIP, "").toLowerCase();
// How a command line is read. Quotes are dropped first, so `c""argo` is the name the shell will run. A line is cut into segments at
// ; & | ( ) and backticks: each segment starts a program of its own. Backslashes stay in a word, so a Windows path keeps its last
// part (C:\x\cargo.exe is cargo); every word is also judged with them removed (a POSIX shell reads car\go as cargo).
const unquote = (text) => String(text).replace(/["']/g, "");
const segmentsOf = (text) => unquote(text).split(/[;&|()`\r\n]+/).map((segment) => segment.split(/[\s<>]+/).filter(Boolean)).filter((segment) => segment.length);
const words = (text) => segmentsOf(text).flat();
const readings = (token) => (token.includes("\\") ? [token, token.replaceAll("\\", "")] : [token]);
// Words that only introduce the program that follows them.
const LEADERS = new Set([...WRAPPERS, "exec", "call", "command", "dlx", "then", "do", "else"]);
/** The program a list of words starts: the first word that is neither a flag, an assignment nor a word that introduces another program. */
const commandOf = (tokens) => tokens.find((token) => !isFlag(token) && !readings(token).some((reading) => LEADERS.has(programName(reading))));
/** The program and arguments a spawn-like call will really run: a cmd.exe /c shim is unwrapped, an exec command string is split. */
export function logicalCall(kind, first, second, third) {
  if (kind === "exec" || kind === "execSync") { const [program, ...rest] = words(first); return { program: program ?? "", args: rest, shell: true, line: String(first) }; }
  if (kind === "fork") return { program: process.execPath, args: [String(first), ...(Array.isArray(second) ? second.map(String) : [])], shell: false };
  const args = Array.isArray(second) ? second.map(String) : [];
  const options = Array.isArray(second) ? third : second;
  const unwrapped = unwrapCmdShim(first, args);
  return { program: String(unwrapped.cmd), args: unwrapped.args ?? args, shell: Boolean(options?.shell) };
}

/**
 * The refusal sentence for a call, or null when it may run. `allowList` false applies the compiler rule only. `line` is the whole
 * command string of an exec call, so its segments are known.
 */
export function spawnRefusal({ program, args = [], shell = false, line }, { allowList = true } = {}) {
  const name = programName(program);
  const programs = readings(String(program ?? "")).map(programName);
  const raw = args.map(String);
  const shellLine = shell || SHELLS.has(name);
  const wrapper = WRAPPERS.has(name) || shell;
  // The word lists that may each start a program: every segment of a shell line, or the arguments of a wrapper.
  const segments = line !== undefined ? segmentsOf(line) : shellLine ? raw.flatMap((arg) => segmentsOf(arg)) : wrapper ? [raw] : [];
  const commands = [...programs, ...segments.map(commandOf).filter(Boolean).flatMap(readings).map(programName)];
  const short = commands.find((word) => REFUSED_AS_COMMAND.includes(word));
  if (short) return `${short} is a compiler`;
  const named = programs.find((word) => REFUSED_COMPILERS.includes(word));
  if (named) return `${named} is a compiler`;
  const rest = wrapper || shellLine ? segments.flat().flatMap(readings) : raw;
  const names = [name, ...rest].map((token) => (token.startsWith("-") ? token : programName(token)));
  // A wrapper's every token may be the program it runs; any other program is judged by itself and its first subcommand.
  for (const index of wrapper || shellLine ? names.keys() : [0]) {
    const word = names[index];
    const sub = names.slice(index + 1).find((token) => !token.startsWith("-"));
    if (REFUSED_COMPILERS.includes(word)) return `${word} is a compiler`;
    if (word === "tauri" && ["build", "dev"].includes(sub)) return `\`tauri ${sub}\` is a compiler`;
    if (word === "swift" && ["build", "run", "test"].includes(sub)) return "`swift build` is a compiler";
    if (word === "go" && ["build", "install", "run", "test"].includes(sub)) return "`go build` is a compiler";
  }
  if (allowList && !PACKAGE_ALLOWLIST.includes(name)) return `${name || "(empty)"} is not on the package allow-list (${PACKAGE_ALLOWLIST.join(", ")})`;
  return null;
}

export function assertSpawnAllowed(call, options) {
  const reason = spawnRefusal(call, options);
  if (reason) throw new SpawnRefusedError(`right-release package never starts a compiler and starts only allow-listed programs: refused ${programName(call.program)}${call.args?.length ? ` ${call.args.slice(0, 4).join(" ")}` : ""} (${reason}); ${NEW_FLOW}`);
}

const SYNC = ["spawnSync", "execFileSync", "execSync"];
const ASYNC = ["spawn", "execFile", "exec", "fork"];
let installed = null;
export const spawnChokeActive = () => installed !== null;

/** Wrap node:child_process. Returns the uninstall function; a second install while one is active does nothing. */
export function installSpawnChoke({ target = childProcess, allowList = true, sync = true } = {}) {
  if (installed) return installed.uninstall;
  const originals = new Map();
  const wrap = (name) => {
    const original = target[name];
    originals.set(name, original);
    target[name] = function chokePoint(first, second, third) {
      assertSpawnAllowed(logicalCall(name, first, second, third), { allowList });
      return original.apply(this, arguments);
    };
    // util.promisify(execFile) and (exec) use a custom form; it goes through the same check.
    const custom = original[promisify.custom];
    if (typeof custom === "function") {
      target[name][promisify.custom] = function chokePointAsync(first, second, third) {
        assertSpawnAllowed(logicalCall(name, first, second, third), { allowList });
        return custom.apply(this, arguments);
      };
    }
  };
  [...SYNC, ...ASYNC].forEach(wrap);
  if (sync && target === childProcess) module.syncBuiltinESMExports();
  const uninstall = () => {
    for (const [name, original] of originals) target[name] = original;
    if (sync && target === childProcess) module.syncBuiltinESMExports();
    installed = null;
  };
  installed = { uninstall };
  return uninstall;
}

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
/** Install according to the environment: the full rule for a right-release script, the compiler rule for any other node process. */
export function installSpawnChokeFromEnvironment(env = process.env, entry = process.argv[1]) {
  if (env[CHOKE_ENV] !== "1") return false;
  const own = typeof entry === "string" && path.resolve(entry).startsWith(TOOL_ROOT + path.sep);
  installSpawnChoke({ allowList: own });
  return true;
}

const TOOLCHAIN_DIR = /[\\/]\.cargo[\\/]bin[\\/]?$|[\\/]\.rustup[\\/]|[\\/]rustup[\\/]toolchains[\\/]/i;
/** A PATH without the Rust toolchain folders, so a script the sign half starts (a shell is not followed by the choke) finds no cargo by name. */
export const pathWithoutToolchains = (value, delimiter = path.delimiter) => String(value ?? "").split(delimiter).filter((dir) => dir && !TOOLCHAIN_DIR.test(dir)).join(delimiter);
/** The environment a package process hands to everything it starts: the choke follows into node children, and PATH names no Rust toolchain. */
export function chokeEnvironment(env = process.env, delimiter = path.delimiter) {
  const preload = `--import=${pathToFileURL(path.join(TOOL_ROOT, "spawn-choke-preload.mjs")).href}`;
  const options = String(env.NODE_OPTIONS ?? "");
  const pathKeys = Object.keys(env).filter((key) => key.toUpperCase() === "PATH");
  return { [CHOKE_ENV]: "1", NODE_OPTIONS: options.includes("spawn-choke-preload.mjs") ? options : `${options} ${preload}`.trim(), ...Object.fromEntries(pathKeys.map((key) => [key, pathWithoutToolchains(env[key], delimiter)])) };
}

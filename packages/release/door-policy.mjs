import path from "node:path";

const CARGO_COMPILES = new Set(["build", "b", "check", "c", "clippy", "test", "t", "run", "r", "bench", "doc", "d", "rustc", "install", "tauri"]);
const TAURI_BUILDS = new Set(["build", "dev", "bundle", "android", "ios"]);
const RELEASE_COMMANDS = new Set(["dev", "test", "stage-sidecar", "release", "build", "package", "qa", "upload", "publish", "publish-update", "github", "sign-windows", "sign-updater", "create-mac-updater", "web-build", "swift-package", "recipe-build", "sign-candidate"]);
const RUNNERS = new Set(["pnpm", "npm", "npx", "yarn", "bunx", "pnpx"]);
const SHELLS = new Set(["bash", "sh", "zsh", "dash", "fish", "pwsh", "powershell", "cmd"]);
const CARGO_VALUE_OPTIONS = new Set(["-C", "--config", "--color", "-Z", "--manifest-path"]);
const WRAPPERS = new Set(["env", "command", "exec", "time", "nice", "nohup", "sudo", "timeout"]);
const KEYWORDS = new Set(["if", "then", "elif", "else", "fi", "do", "done", "while", "until", "{", "}", "!", "function"]);
const XCODE_ACTIONS = new Set(["build", "archive", "test", "build-for-testing", "test-without-building", "analyze", "install", "installsrc", "clean"]);
const XCODE_READONLY = new Set(["-version", "-list", "-showsdks", "-showBuildSettings", "-showdestinations", "-showTestPlans", "-help", "-usage", "-checkFirstLaunchStatus", "-exportLocalizations"]);
const SWIFT_COMPILES = new Set(["build", "test", "run"]);
const GRADLE_READONLY = new Set(["--version", "-v", "-version", "--help", "-h", "-?", "help", "tasks", "dependencies", "projects", "properties", "--stop", "--status"]);
const FRONTEND_BUNDLERS = new Set(["webpack", "rollup", "esbuild", "tsup", "parcel"]);
const SCRIPT_BUILDS = /^(build|bundle|package|dist|compile|release|tauri|android|ios|xcode|gradle|test|tests|e2e|qa)(:|$)/;
const XCRUN_VALUE_OPTIONS = new Set(["--sdk", "-sdk", "--toolchain", "-toolchain", "--log", "-f", "--find", "--run"]);
const SWIFT_VALUE_OPTIONS = new Set(["--package-path", "-c", "--configuration", "--build-path", "--scratch-path", "--cache-path", "--sdk", "--toolchain", "-Xswiftc", "-Xcc", "-Xlinker", "--triple", "--arch", "-j", "--jobs"]);
const GRADLE_VALUE_OPTIONS = new Set(["-p", "--project-dir", "-b", "--build-file", "-c", "--settings-file", "-g", "--gradle-user-home", "-I", "--init-script", "--max-workers", "--console", "-x", "--exclude-task", "--project-cache-dir"]);
const VITE_VALUE_OPTIONS = new Set(["--config", "-c", "--mode", "-m", "--base", "--logLevel", "-l", "--outDir", "--target", "--assetsDir", "--filter"]);
const wordsOf = (argv, valued) => { const out = []; for (let i = 0; i < argv.length; i++) { const w = argv[i]; if (w.startsWith("-")) { if (valued.has(w)) i++; continue; } out.push(w); } return out; };
const firstWord = (argv, valued) => wordsOf(argv, valued)[0] ?? null;
const DOOR_TOOLS = new Set(["cargo", "tauri", "right-release", "xcodebuild", "swift", "swiftc", "gradle", "gradlew", "vite", ...FRONTEND_BUNDLERS]);

export function simpleCommands(command) {
  return pipedCommands(command).map((c) => c.argv);
}

function pipedCommands(command) {
  const out = []; let words = []; let word = ""; let quote = null; let has = false; let pipe = false; let sep = "start";
  const stack = []; let next = 0;
  const OPEN = { if: "fi", while: "done", until: "done", for: "done", case: "esac", "{": "}" };
  const flushWord = () => { if (has) { words.push(word); word = ""; has = false; } };
  const flushCmd = (nextSep = ";") => {
    flushWord();
    if (words.length) {
      let w = 0;
      while (w < words.length && ["fi", "done", "esac", "}"].includes(words[w]) && stack.length) { stack.pop(); w++; }
      const scope = stack.map((b) => b.id).join("/");
      if (pipe && out.length) out[out.length - 1].pipesOut = true;
      out.push({ argv: words, piped: pipe && out.length ? out[out.length - 1].argv : null, pipesOut: false, after: sep, scope });
      for (; w < words.length; w++) if (OPEN[words[w]] && (w === 0 || ["then", "do", "else", "elif", "{", "!", "time"].includes(words[w - 1]) || OPEN[words[w - 1]])) stack.push({ id: next++, kind: words[w] });
      for (const x of words) if (["fi", "done", "esac", "}"].includes(x) && x !== words[0] && stack.length) stack.pop();
    }
    words = []; pipe = nextSep === "|"; sep = nextSep;
  };
  for (let i = 0; i < command.length; i++) {
    const ch = command[i];
    if (quote) { if (ch === quote) quote = null; else if (ch === "\\" && quote === '"' && i + 1 < command.length) { word += command[++i]; } else word += ch; has = true; continue; }
    if (ch === "'" || ch === '"') { quote = ch; has = true; continue; }
    if (ch === "\\" && i + 1 < command.length) { word += command[++i]; has = true; continue; }
    if (ch === "|" && command[i + 1] === "|") { flushCmd("||"); i++; continue; }
    if (ch === "&" && command[i + 1] === "&") { flushCmd("&&"); i++; continue; }
    if (ch === "|") { flushCmd("|"); continue; }
    if (ch === "(") { flushCmd(";"); stack.push({ id: next++, kind: "(" }); continue; }
    if (ch === ")") { const top = stack[stack.length - 1]; flushCmd(";"); if (top && top.kind !== "case" && stack.length) stack.pop(); continue; }
    if (ch === ";" || ch === "\n" || ch === "&") { flushCmd(ch === "&" ? "&" : ";"); continue; }
    if (/\s/.test(ch)) { flushWord(); continue; }
    word += ch; has = true;
  }
  flushCmd();
  return out;
}

const base = (word) => path.basename(String(word ?? "")).replace(/\.(exe|cmd|bat|mjs|js)$/i, "");

function stripWrappers(argv) {
  let a = [...argv];
  for (;;) {
    while (a.length && KEYWORDS.has(a[0])) a = a.slice(1);
    while (a.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(a[0])) a = a.slice(1);
    if (a.length && KEYWORDS.has(a[0])) continue;
    if (a.length && WRAPPERS.has(base(a[0]))) { const w = base(a[0]); a = a.slice(1); while (a.length && a[0].startsWith("-")) a = a.slice(a[0] === "-u" || a[0] === "-n" ? 2 : 1); if (w === "timeout" && a.length && /^\d/.test(a[0])) a = a.slice(1); continue; }
    return a;
  }
}

function withoutRedirects(argv) {
  const out = [];
  for (let i = 0; i < argv.length; i++) {
    if (/^(\d*|&)(>>?|<)(&\d*)?$/.test(argv[i])) { i++; continue; }
    if (/^(\d*|&)(>>?|<)/.test(argv[i])) continue;
    out.push(argv[i]);
  }
  return out;
}

function argvViolation(argv, depth = 0, stdin = null) {
  let a = stripWrappers(withoutRedirects(argv));
  if (!a.length) return null;
  let tool = base(a[0]);
  if (depth < 4 && (SHELLS.has(tool.toLowerCase()) || tool === "eval")) {
    const flag = a.findIndex((w, i) => i > 0 && /^(-[a-zA-Z]*c[a-zA-Z]*|\/c|-Command|-command)$/.test(w));
    const script = tool === "eval" ? a.slice(1).join(" ") : flag > 0 ? a.slice(flag + 1).join(" ") : null;
    return script ? doorViolation(script, depth + 1) : null;
  }
  if (tool === "xargs" && a.length > 1) {
    const inner = a.slice(1).filter((w) => !w.startsWith("-"));
    const echoed = stdin && ["echo", "printf"].includes(base(stdin[0])) ? stdin.slice(base(stdin[0]) === "printf" ? 2 : 1).filter((w) => !/^-[neE]+$/.test(w)).flatMap((w) => w.split(/\s+/).filter(Boolean)) : null;
    if (echoed) return argvViolation([...inner, ...echoed], depth + 1);
    if (DOOR_TOOLS.has(base(inner[0])) || RUNNERS.has(base(inner[0])) || base(inner[0]) === "node") { const v = argvViolation(inner, depth + 1); return v ?? `${base(inner[0])} (arguments from xargs)`; }
    return argvViolation(inner, depth + 1);
  }
  if (RUNNERS.has(tool)) {
    let rest = a.slice(1).filter((w, i, all) => !(w.startsWith("-") || (i > 0 && ["--filter", "-F", "--dir", "-C", "--prefix"].includes(all[i - 1]))));
    if (["exec", "dlx", "x"].includes(rest[0])) rest = rest.slice(1);
    const script = rest[0] === "run" || rest[0] === "run-script";
    if (script) rest = rest.slice(1);
    if (!rest.length) return null;
    // The command keeps its own options (`--platform mac`): the filter above only finds which tool the runner starts.
    if (!script && DOOR_TOOLS.has(base(rest[0]))) { const at = a.indexOf(rest[0], 1); a = at > 0 ? a.slice(at) : rest; tool = base(a[0]); }
    else if (SCRIPT_BUILDS.test(rest[0])) return `${tool} ${rest[0]}`;
    else if (script) return null;
    else { a = rest; tool = base(a[0]); }
  }
  if (tool === "rightkit-gate" || tool === "rustright") return null;
  if (tool === "tauri" && TAURI_BUILDS.has(a[1])) return `tauri ${a[1]}`;
  if (tool === "xcrun" && a.length > 1) {
    let rest = a.slice(1);
    while (rest.length && rest[0].startsWith("-")) rest = XCRUN_VALUE_OPTIONS.has(rest[0]) ? rest.slice(2) : rest.slice(1);
    return rest.length ? argvViolation(rest, depth + 1, stdin) : null;
  }
  if (tool === "xcodebuild") {
    const words = a.slice(1);
    const action = words.find((w) => XCODE_ACTIONS.has(w));
    if (action) return `xcodebuild ${action}`;
    return words.some((w) => XCODE_READONLY.has(w)) ? null : "xcodebuild build";
  }
  if (tool === "swift") { const sub = firstWord(a.slice(1), SWIFT_VALUE_OPTIONS); if (sub && SWIFT_COMPILES.has(sub)) return `swift ${sub}`; }
  if (tool === "swiftc") return "swiftc";
  if (tool === "gradle" || tool === "gradlew") {
    const tasks = wordsOf(a.slice(1), GRADLE_VALUE_OPTIONS);
    const building = tasks.find((t) => !GRADLE_READONLY.has(t));
    return building ? `gradle ${building}` : null;
  }
  if (tool === "vite" && wordsOf(a.slice(1), VITE_VALUE_OPTIONS).includes("build")) return "vite build";
  if (FRONTEND_BUNDLERS.has(tool)) return tool;
  if (tool === "cargo") {
    let sub = null;
    for (let i = 1; i < a.length; i++) {
      if (CARGO_VALUE_OPTIONS.has(a[i])) { i++; continue; }
      if (!a[i].startsWith("-") && !a[i].startsWith("+")) { sub = a[i]; break; }
    }
    if (sub === "tauri" && TAURI_BUILDS.has(a[a.indexOf("tauri") + 1])) return `cargo tauri ${a[a.indexOf("tauri") + 1]}`;
    if (sub && CARGO_COMPILES.has(sub) && sub !== "tauri") return passing?.has(`cargo ${sub}`) ? null : `cargo ${sub}`;
    return null;
  }
  const releaseArgs = tool === "right-release" ? a.slice(1) : tool === "node" && a[1] && /right-release(\.mjs)?$/.test(a[1]) ? a.slice(2) : null;
  if (releaseArgs) {
    if (releaseArgs[0]?.startsWith("-") && !["-h", "--help", "-v", "--version"].includes(releaseArgs[0])) return "right-release build";
    if (signHalfOnly(releaseArgs)) return null;
    if (RELEASE_COMMANDS.has(releaseArgs[0])) return `right-release ${releaseArgs[0]}`;
    if (releaseArgs[0] === "cargo-target") return "right-release cargo-target";
    if (["dmg", "addon"].includes(releaseArgs[0]) && releaseArgs[1] === "build") return `right-release ${releaseArgs[0]} build`;
  }
  if (tool === "node" && a[1] && /(^|[\/])(build-release|release|upload-release|publish-update)\.mjs$/.test(a[1])) return "right-release build";
  return null;
}

export function substitutions(command) {
  return splitSubstitutions(command).bodies;
}

function splitSubstitutions(command) {
  const out = []; let quote = null; let rest = ""; let from = 0;
  const cut = (start, end, body) => { out.push(body); rest += `${command.slice(from, start)}_SUBST_`; from = end; };
  for (let i = 0; i < command.length; i++) {
    const ch = command[i];
    if (quote === "'") { if (ch === "'") quote = null; continue; }
    if (ch === "\\") { i++; continue; }
    if (ch === "'" && quote !== '"') { quote = "'"; continue; }
    if (ch === '"') { quote = quote === '"' ? null : '"'; continue; }
    if (ch === "`") { const end = command.indexOf("`", i + 1); if (end < 0) { cut(i, command.length, command.slice(i + 1)); break; } cut(i, end + 1, command.slice(i + 1, end)); i = end; continue; }
    if (ch === "$" && command[i + 1] === "(" && command[i + 2] !== "(") {
      let depth = 0; let j = i + 1;
      const openCases = (to) => (command.slice(i + 2, to).match(/\bcase\b/g) ?? []).length - (command.slice(i + 2, to).match(/\besac\b/g) ?? []).length;
      for (; j < command.length; j++) { if (command[j] === "(") depth++; else if (command[j] === ")" && depth === 1 && openCases(j) > 0) continue; else if (command[j] === ")" && --depth === 0) break; }
      cut(i, j + 1, command.slice(i + 2, j)); i = j;
    }
  }
  return { bodies: out, rest: rest + command.slice(from) };
}

export function doorViolation(command, depth = 0) {
  if (typeof command !== "string" || !command.trim()) return null;
  const { bodies, rest } = splitSubstitutions(command);
  if (depth < 4) for (const inner of bodies) { const v = doorViolation(inner, depth + 1); if (v) return v; }
  const vars = {};
  const commands = pipedCommands(rest);
  for (const [index, { argv, piped, pipesOut, after, scope }] of commands.entries()) {
    let a = argv;
    while (a.length && (KEYWORDS.has(a[0]) || a[0] === "time" || (a[0] === "-p" && argv[0] === "time"))) a = a.slice(1);
    while (a.length && ["export", "declare", "local", "readonly", "typeset"].includes(a[0])) a = a.slice(1).filter((w) => !w.startsWith("-"));
    const assigns = []; while (a.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(a[0])) { assigns.push(a[0]); a = a.slice(1); }
    const prev = commands[index - 1]?.argv;
    const decided = prev?.length === 1 && ((after === "&&" && prev[0] === "true") || (after === "||" && prev[0] === "false"));
    const sure = !piped && !pipesOut && (after === "start" || after === ";" || decided);
    if (!a.length) { for (const w of assigns) { const k = w.slice(0, w.indexOf("=")); vars[k] = { value: w.slice(k.length + 1), sure, scope }; } continue; }
    const head = stripWrappers(a);
    const ref = /^\$(?:\{([A-Za-z_][A-Za-z0-9_]*)\}|([A-Za-z_][A-Za-z0-9_]*))$/.exec(head[0] ?? "");
    if (ref) {
      const name = ref[1] ?? ref[2];
      if (!(name in vars)) return `\$${name} (a command the text does not name)`;
      const set = vars[name];
      if (!set.sure || !(scope === set.scope || scope.startsWith(`${set.scope}/`) || set.scope === "")) {
        const empty = argvViolation(head.slice(1), 0, piped ? stripWrappers(withoutRedirects(piped)) : null);
        if (empty) return empty;
      }
      a = [...set.value.split(/\s+/).filter(Boolean), ...head.slice(1)];
    }
    const v = argvViolation(a, 0, piped ? stripWrappers(withoutRedirects(piped)) : null);
    if (v) return v;
  }
  return null;
}

// Clippy is compilation work. Preflight never promises a compiler invocation.
// Adrian's standing rule (AGENTS.md, "Build, test & publish locally on the Mac or Dell" and "Sign every locally installed binary"): the app's agent signs
// and installs on the machine it runs on. Since 0.6.120 `package --platform mac|win` is the sign half: it starts no compiler (the tripwire is armed) and its only
// input is what `gate stored` holds for the commit, so it cannot route around the gate; `qa --stage installed` opens only a sealed release that sign half made.
// Both refuse by themselves without that input. Every other form of both commands, and every other release command, stays behind the door.
const optionValue = (args, name) => { const i = args.findIndex((x) => x === name || x.startsWith(`${name}=`)); return i < 0 ? null : args[i].includes("=") ? args[i].split("=").slice(1).join("=") : (args[i + 1] ?? null); };
export function signHalfOnly(args) {
  if (args[0] === "package") return ["mac", "win"].includes(optionValue(args, "--platform"));
  if (args[0] === "qa") return optionValue(args, "--stage") === "installed";
  return false;
}

export const CLIPPY_ROUTE = "rightkit-gate --to compile";

export function doorDenial(violation) {
  return [
    "[HOOK:one-door:block]",
    `Why: ${violation} is outside the managed build route.`,
    "Run rightkit-gate --to preflight for checks alone or " + CLIPPY_ROUTE + " for local compilation and tests.",
    "Public repositories also support rightkit-gate --to ci after local compilation or rightkit-gate --to ci-only after preflight with no local compile.",
    "Packaging and publication use the release workflow.",
  ].join("\n");
}

// Adrian, 9 December 2026 (O3; SSOT D12, Linux runs direct): "On Linux, the cloud agents can compile". In a Linux cloud
// container, and nowhere else, plain cargo check, test, clippy and build pass the hook. The Dell and the Mac are unchanged, and
// so is every other tool on Linux. Class A still runs in CI before anything lands or publishes.
let passing = null;
const LINUX_CLOUD_CARGO = new Set(["cargo check", "cargo c", "cargo test", "cargo t", "cargo clippy", "cargo build", "cargo b"]);

export function linuxCloudContainer(host = {}) {
  const platform = host.platform ?? process.platform;
  const env = host.env ?? process.env;
  return platform === "linux" && env.CLAUDE_CODE_REMOTE === "true";
}

export function claudeDoorDecision(input, host = {}) {
  const command = input?.tool_input?.command ?? input?.tool_input?.cmd ?? input?.command ?? null;
  // Each plain cargo call is passed where it is found, so a refused command beside it in the same text is still found.
  passing = linuxCloudContainer(host) ? LINUX_CLOUD_CARGO : null;
  let violation;
  try { violation = doorViolation(typeof command === "string" ? command : ""); } finally { passing = null; }
  return violation
    ? { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: doorDenial(violation) } }
    : {};
}

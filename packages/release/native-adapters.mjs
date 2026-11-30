import { createHash } from "node:crypto";
import nodeFs from "node:fs";
import path from "node:path";
import { SIGNING_FILE_ENV } from "./adapter-env.mjs";

export const NATIVE_ADAPTERS = Object.freeze({
  xcodegen: Object.freeze({ adapter: "rightkit-xcodegen" }),
  xcodebuild: Object.freeze({ adapter: "rightkit-xcodebuild" }),
  gradle: Object.freeze({ adapter: "rightkit-gradle" }),
  cmake: Object.freeze({ adapter: "rightkit-cmake" }),
});

const base = (command) => path.basename(String(command ?? "").replaceAll("\\", "/")).replace(/\.(exe|cmd|bat)$/i, "").toLowerCase();
export const nativeToolOf = (command) => { const b = base(command); const tool = b === "gradlew" ? "gradle" : b; return Object.hasOwn(NATIVE_ADAPTERS, tool) ? tool : null; };

const PATH_VALUED = Object.freeze({ xcodegen: ["--spec", "--project"], xcodebuild: ["-project", "-exportOptionsPlist"], gradle: ["-p", "--project-dir"], cmake: ["-S"] });

export function nativeToolLaunch(tool, args, { cwd }) {
  const words = args.map(String);
  const refuse = (message) => ({ refusal: { code: "RK_NATIVE_TOOL_REFUSED", message: `${tool} ${words.join(" ")}: ${message}; a snapshot-bound call names only the snapshot, so it is not sent` } });
  const pathValued = PATH_VALUED[tool] ?? [];
  const relative = (flag, value) => {
    if (!(path.isAbsolute(value) || path.win32.isAbsolute(value))) return { value };
    const rel = path.relative(path.resolve(cwd), path.resolve(value));
    if (rel === "") return { value: "." };
    if (rel.startsWith("..") || path.isAbsolute(rel)) return { problem: `${flag} ${value} is outside the step's directory ${cwd}` };
    return { value: rel.split(path.sep).join("/") };
  };
  const out = [];
  for (let i = 0; i < words.length; i += 1) {
    const word = words[i];
    const inline = word.startsWith("--") && word.includes("=") && pathValued.includes(word.slice(0, word.indexOf("=")));
    if (inline) {
      const flag = word.slice(0, word.indexOf("="));
      const made = relative(flag, word.slice(flag.length + 1));
      if (made.problem) return refuse(made.problem);
      out.push(`${flag}=${made.value}`);
      continue;
    }
    out.push(word);
    if (!pathValued.includes(word) || i + 1 >= words.length) continue;
    i += 1;
    const made = relative(word, words[i]);
    if (made.problem) return refuse(made.problem);
    out.push(made.value);
  }
  return { args: out };
}

export const NATIVE_SIGNING_FILE_ENV = SIGNING_FILE_ENV;
export const NATIVE_SIGNING_FILE_CAPABILITY = "native-signing-file-v1";
export const NATIVE_SIGNING_FILE_UNSUPPORTED = "RK_NATIVE_SIGNING_FILE_UNSUPPORTED";
export const SIGNING_FILE_MAX_BYTES = 16 * 1024;

export function signingFileProblem(file, { signerRoot, fsOps = nodeFs, platform = process.platform } = {}) {
  const shown = String(file);
  if (typeof file !== "string" || shown.includes("\0") || !path.isAbsolute(shown) || shown.split(/[\\/]/).some((part) => part === "." || part === "..")) return `signing file ${shown} must be an absolute path without \`.\` or \`..\``;
  const name = path.basename(shown);
  if (name.length > 128 || name.startsWith(".") || !/^[A-Za-z0-9._-]+$/.test(name)) return `signing file name ${JSON.stringify(name)} must be 1 to 128 of A-Z, a-z, 0-9, '.', '_' and '-', not starting with '.'`;
  let root;
  try { root = fsOps.realpathSync(signerRoot); } catch { return `the signer root ${signerRoot} cannot be resolved`; }
  let meta;
  try { meta = fsOps.lstatSync(shown); } catch (error) { return `signing file ${shown} is not readable: ${error.code ?? error.message}`; }
  if (!meta.isFile()) return `signing file ${shown} is not a regular file (a link or a directory is refused)`;
  if (meta.size === 0 || meta.size > SIGNING_FILE_MAX_BYTES) return `signing file ${shown} must hold 1 to ${SIGNING_FILE_MAX_BYTES} bytes`;
  let parent;
  try { parent = fsOps.realpathSync(path.dirname(shown)); } catch { return `the directory of signing file ${shown} cannot be resolved`; }
  if (parent !== root && !parent.startsWith(root.endsWith(path.sep) ? root : root + path.sep)) return `signing file ${shown} is not inside the signer root ${root}`;
  if (platform !== "win32") {
    if ((meta.mode & 0o077) !== 0) return `signing file ${shown} must be reachable by its owner only`;
    let dir;
    try { dir = fsOps.statSync(parent); } catch { return `the directory of signing file ${shown} is writable by others`; }
    if ((dir.mode & 0o022) !== 0) return `the directory of signing file ${shown} is writable by others`;
  }
  return null;
}

export function nativeSigningFileRefusal(tool, signingFile, { signerRoot } = {}) {
  if (signingFile === undefined || signingFile === null || signingFile === "") return null;
  const entry = NATIVE_ADAPTERS[tool];
  const shape = signerRoot === undefined ? null : signingFileProblem(signingFile, { signerRoot });
  return { code: NATIVE_SIGNING_FILE_UNSUPPORTED, message: `${tool}: a signing-properties file handoff (${NATIVE_SIGNING_FILE_ENV}, path only) needs the broker capability ${NATIVE_SIGNING_FILE_CAPABILITY}, which no RustRight broker advertises: its ${entry?.adapter ?? tool} adapter admits no environment, and the signed Android release phase is an open policy (the release task itself is refused by the grammar)${shape ? `; the file is also not acceptable (${shape})` : ""}; nothing was sent, and the path is never forwarded in an argument or an environment` };
}

export const NATIVE_STATE_LEAVES = Object.freeze({
  xcodegenCache: "cache", derivedData: "derived-data", archive: "archive/App.xcarchive", export: "export", results: "results",
  gradleHome: "gradle-user-home", gradleCache: "project-cache", gradleBuild: "gradle-build", gradleInit: "output.init.gradle", cmakeBuild: "cmake-build", cmakeInstall: "cmake-install",
});

export const nativeRunToken = (jobId) => (typeof jobId === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(jobId) ? jobId : `j${createHash("sha256").update(String(jobId)).digest("hex").slice(0, 32)}`);

export function nativeStateDir(outputDir, tool, relativeCwd = "") {
  const key = String(relativeCwd).split(/[\\/]/).filter((part) => part !== "" && part !== ".").join("/");
  return path.join(outputDir, "native", tool, createHash("sha256").update(key).digest("hex"));
}

export const nativeStateNeeded = (tool, args) => tool !== "xcodegen" || args.map(String).includes("--use-cache");

const XCODEBUILD_VALUED = new Set(["-project", "-scheme", "-configuration", "-destination", "-sdk", "-testPlan", "-exportOptionsPlist"]);
const XCODEBUILD_TEST_ACTIONS = ["test", "test-without-building", "build-for-testing"];
function xcodebuildMode(args) {
  if (args.includes("-exportArchive")) return "export";
  const actions = [];
  for (let i = 0; i < args.length; i += 1) {
    const word = args[i];
    if (XCODEBUILD_VALUED.has(word)) { i += 1; continue; }
    if (!word.startsWith("-") && !word.includes("=")) actions.push(word);
  }
  if (actions.includes("archive")) return "archive";
  return actions.some((action) => XCODEBUILD_TEST_ACTIONS.includes(action)) ? "test" : "build";
}
const cmakeMode = (args) => (args[0] === "--build" ? "build" : args[0] === "--install" ? "install" : "configure");

export function nativeManagedOutputs(tool, args, { state, jobId } = {}) {
  const caller = args.map(String);
  const at = (leaf) => path.join(state, leaf);
  const L = NATIVE_STATE_LEAVES;
  const out = [];
  const add = (role, file, extra = {}) => out.push({ role, path: file, ...extra });
  if (tool === "xcodegen") { if (caller.includes("--use-cache")) add("cache", at(L.xcodegenCache)); }
  else if (tool === "xcodebuild") {
    const mode = xcodebuildMode(caller);
    if (mode === "export") { add("archive", at(L.archive)); add("export", at(L.export)); }
    else {
      add("derived-data", at(L.derivedData));
      if (mode === "archive") add("archive", at(L.archive));
      if (mode === "test") add("result-bundle", jobId === undefined ? null : path.join(at(L.results), `${nativeRunToken(jobId)}.xcresult`), jobId === undefined ? { unresolved: true } : {});
    }
  } else if (tool === "gradle") {
    add("gradle-user-home", at(L.gradleHome)); add("project-cache", at(L.gradleCache)); add("build-tree", at(L.gradleBuild)); add("init-script", at(L.gradleInit));
  } else if (tool === "cmake") {
    add("build-tree", at(L.cmakeBuild));
    if (cmakeMode(caller) !== "build") add("install-tree", at(L.cmakeInstall));
  }
  return { outputs: out };
}

export function nativeOutputsFromReceipt(managed, { tool, args, outputDir, relativeCwd = "", jobId }) {
  const bad = (problem) => ({ ok: false, problem });
  if (managed === null || typeof managed !== "object" || !Array.isArray(managed.outputs)) return bad("the receipt carries no managedOutputs (the broker did not report the native call's output mapping)");
  if (typeof outputDir !== "string" || outputDir === "") return bad("the job's verified output directory is not known");
  const state = nativeStateDir(outputDir, tool, relativeCwd);
  const expected = nativeManagedOutputs(tool, args, { state, jobId });
  if (managed.tool !== tool) return bad(`the receipt maps a ${JSON.stringify(managed.tool)} call, not ${tool}`);
  if (typeof managed.state !== "string" || path.normalize(managed.state) !== path.normalize(state)) return bad(`the receipt's state ${JSON.stringify(managed.state)} is not the job's managed state ${state}`);
  if (managed.outputs.length !== expected.outputs.length) return bad(`the receipt maps ${managed.outputs.length} output(s), the call's grammar maps ${expected.outputs.length}`);
  for (let i = 0; i < expected.outputs.length; i += 1) {
    const got = managed.outputs[i];
    const exp = expected.outputs[i];
    if (got?.role !== exp.role) return bad(`receipt output ${i} is role ${JSON.stringify(got?.role)}, expected ${exp.role}`);
    if (typeof got.path !== "string") return bad(`receipt output ${exp.role} has no path`);
    if (!exp.unresolved && path.normalize(got.path) !== path.normalize(exp.path)) return bad(`receipt output ${exp.role} is ${got.path}, expected ${exp.path}`);
    if (exp.unresolved && path.dirname(path.normalize(got.path)) !== path.join(state, NATIVE_STATE_LEAVES.results)) return bad(`receipt output ${exp.role} ${got.path} is not under ${path.join(state, NATIVE_STATE_LEAVES.results)}`);
  }
  const outputs = managed.outputs.map(({ role, path: file }) => ({ role, path: file }));
  return { ok: true, state, outputs, byRole: Object.fromEntries(outputs.map(({ role, path: file }) => [role, file])) };
}

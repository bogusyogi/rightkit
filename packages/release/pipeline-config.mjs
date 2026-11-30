import { admitHookString, admitInvocation } from "./pipeline-admission.mjs";
import { makeGeneratorAdmitter } from "./pipeline-generators.mjs";

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const escapePointer = (key) => String(key).replaceAll("~", "~0").replaceAll("/", "~1");

export const PIPELINE_CONFIG_ROOTS = Object.freeze(["development", "targets", "nativeAssembly", "sidecars", "web"]);
const COMMAND_KEYS = ["cmd", "node", "args", "cwd", "timeoutMs", "nodeFlags", "env", "nodeOptions", "envFile", "shell"];

export function stageOfPointer(pointer) {
  const parts = pointer.split("/").slice(1);
  if (parts[0] === "development") {
    if (parts[3] === "install") return "dev-install";
    return "dev-build";
  }
  if (parts[0] === "targets") {
    if (parts[2] === "gradle") return "android-build";
    if (["winPackage", "macPackage", "iosPackage"].includes(parts[2])) return "recipe-prepare";
    const hook = parts[2];
    if (hook === "prePackage") return "build";
    if (hook === "package") return "package";
    if (hook === "postSign") return "post-sign";
    if (hook === "publish" || hook === "upload") return "publish";
    return "build";
  }
  if (parts[0] === "nativeAssembly") return "native-assembly";
  if (parts[0] === "sidecars") return "sidecar-stage";
  if (parts[0] === "web") return "web-build";
  return "pipeline";
}

export function collectConfigCommands(config) {
  const found = [];
  const visit = (node, pointer, depth) => {
    if (depth > 32) return;
    if (Array.isArray(node)) { node.forEach((item, index) => visit(item, `${pointer}/${index}`, depth + 1)); return; }
    if (!isObject(node)) return;
    if (typeof node.cmd === "string" || typeof node.node === "string") {
      const step = {};
      for (const key of COMMAND_KEYS) if (key in node) step[key] = node[key];
      found.push({ pointer, stage: stageOfPointer(pointer), step });
    }
    for (const [key, value] of Object.entries(node)) {
      if (key === "args" || key === "nodeFlags" || key === "env") continue;
      visit(value, `${pointer}/${escapePointer(key)}`, depth + 1);
    }
  };
  for (const root of PIPELINE_CONFIG_ROOTS) if (config?.[root] !== undefined) visit(config[root], `/${root}`, 0);
  if (typeof config?.nativeAssembly?.finalizer === "string") found.push({ pointer: "/nativeAssembly/finalizer", stage: "native-assembly", string: config.nativeAssembly.finalizer });
  return found;
}

const UNKNOWN_CODE = /(?:unknown|unresolved|cycle|depth|unregistered|containment)/;
export const ownershipOfCode = (code) => (UNKNOWN_CODE.test(code) ? "unknown" : "app-owned");
export const ruleOfCode = (code) => String(code).split("-")[0];

export function validateConfigPipeline(config, options = {}) {
  const findings = [];
  const app = typeof config?.app === "string" ? config.app : "";
  const admitGenerator = options.registry && options.appRoot
    ? makeGeneratorAdmitter({ registry: options.registry, app, appRoot: options.appRoot, ...(options.containment ? { containment: options.containment } : {}), ...(options.readBytes ? { readBytes: options.readBytes } : {}), ...(options.readText ? { readText: options.readText } : {}) })
    : undefined;
  for (const entry of collectConfigCommands(config)) {
    const common = { scripts: options.scripts, stage: entry.stage, label: entry.pointer, admitGenerator };
    const result = entry.string !== undefined ? admitHookString(entry.string, common) : admitInvocation(entry.step, common);
    if (result.admitted) continue;
    findings.push({
      rule: ruleOfCode(result.code),
      code: result.code,
      pointer: entry.pointer,
      line: options.lineOf ? options.lineOf(entry.pointer) : 1,
      stage: entry.stage,
      ownership: ownershipOfCode(result.code),
      message: result.reason,
    });
  }
  return findings;
}

export function formatFindings(findings, file = "right-release.config.json") {
  return findings.map((finding) => `${file}:${finding.line} [${finding.code}] ${finding.stage} (${finding.ownership}) ${finding.pointer}: ${finding.message}`);
}

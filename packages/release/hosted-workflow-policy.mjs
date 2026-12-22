export const DECLARED_UNRELATED_POLICY = "declared-unrelated";

const FILE_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,60}\.ya?ml$/;
const MIN_REASON = 12;

const RELEASE_MACHINERY = [
  [/\bright-release\b/, "right-release"],
  [/\bxcodebuild\b[^\n]*(?:\barchive\b|-exportArchive\b|-exportOptionsPlist\b)/, "xcodebuild archive/export"],
  [/\bcodesign\b/, "codesign"],
  [/\bnotarytool\b|\bstapler\b/, "notarization"],
  [/\baltool\b|\biTMSTransporter\b|\bupload-testflight\b|\bapp-store-connect\b/i, "App Store upload"],
  [/\bfastlane\b/, "fastlane"],
  [/\bsecurity\s+import\b|\bapple-actions\//, "Apple signing keychain import"],
  [/\bproductbuild\b|\bpkgbuild\b/, "installer package build"],
  [/\bsigntool\b|\bAzureSignTool\b|\bazure\/(?:trusted|artifact)-signing/i, "Windows code signing"],
  [/\btauri(?:-apps\/tauri-action|\s+build\b)/, "Tauri app build"],
];

const PINNED_USES = /^(?:\.\/[^\s]*|docker:\/\/[^\s@]+@sha256:[0-9a-f]{64}|[A-Za-z0-9_.-]+\/[A-Za-z0-9_./-]+@[0-9a-f]{40})$/;

const normalize = (source) => source.replace(/\r\n?/g, "\n");
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const entryReason = (entry) => (isObject(entry) ? entry.reason : entry);

export function declaredUnrelatedShapeProblems(value) {
  if (!isObject(value)) return ["hostedWorkflows must be a policy string or an object"];
  const problems = [];
  for (const key of Object.keys(value)) if (key !== "policy" && key !== "files") problems.push(`hostedWorkflows.${key} is not a known field (policy, files)`);
  if (value.policy !== DECLARED_UNRELATED_POLICY) problems.push(`hostedWorkflows.policy must be "${DECLARED_UNRELATED_POLICY}"`);
  const files = value.files;
  if (!isObject(files) || Object.keys(files).length === 0) {
    problems.push("hostedWorkflows.files must map each workflow file name to the reason it exists");
    return problems;
  }
  for (const [file, entry] of Object.entries(files)) {
    if (!FILE_NAME.test(file)) problems.push(`hostedWorkflows.files has an invalid workflow file name ${JSON.stringify(file)}`);
    if (isObject(entry)) {
      for (const key of Object.keys(entry)) if (key !== "reason" && key !== "idToken") problems.push(`hostedWorkflows.files["${file}"].${key} is not a known field (reason, idToken)`);
      if (entry.idToken !== undefined && (typeof entry.idToken !== "string" || entry.idToken.trim().length < MIN_REASON)) problems.push(`hostedWorkflows.files["${file}"].idToken must say why the workflow mints an OIDC token (at least ${MIN_REASON} characters)`);
    }
    const reason = entryReason(entry);
    if (typeof reason !== "string" || reason.trim().length < MIN_REASON) problems.push(`hostedWorkflows.files["${file}"] must say why the workflow exists (at least ${MIN_REASON} characters)`);
  }
  return problems;
}

function credentialRefusal(file, source, entry) {
  if (/\\[xuU]/.test(source)) return `${file} contains a \\x, \\u or \\U escape; a declared-unrelated workflow must spell every name literally`;
  const rest = source.replace(/\bsecrets\.GITHUB_TOKEN\b/g, "");
  if (/(?<![\w/-])secrets\b(?![\w/-])/i.test(rest)) return `${file} references secrets other than GITHUB_TOKEN (or passes the secrets context on); a declared-unrelated workflow can hold no signing or store credential`;
  for (const [, ref] of source.matchAll(/^\s*(?:-\s+)?uses:\s*["']?([^\s"'#]+)/gm)) {
    if (/\.github\/workflows\//.test(ref)) return `${file} calls the reusable workflow ${ref}; a called workflow is not checked`;
    if (!PINNED_USES.test(ref)) return `${file} uses ${ref}, which is not pinned to a full commit sha (or a local action, or a docker image by digest)`;
  }
  if (/^\s*id-token\s*:\s*write\b/m.test(source) && !(isObject(entry) && entry.idToken)) return `${file} mints an OIDC token (id-token: write) without declaring why; set hostedWorkflows.files["${file}"] to { reason, idToken: "<why>" }`;
  return null;
}

export function declaredUnrelatedRefusal({ declaration, workflows, read, artifacts = [] }) {
  const shape = declaredUnrelatedShapeProblems(declaration);
  if (shape.length) return shape.join("; ");
  const declared = Object.keys(declaration.files).sort();
  const present = [...workflows].sort();
  const undeclared = present.filter((file) => !declared.includes(file));
  if (undeclared.length) return `undeclared hosted workflow file(s): ${undeclared.join(", ")} (declare each in hostedWorkflows.files with its reason, or remove it)`;
  const missing = declared.filter((file) => !present.includes(file));
  if (missing.length) return `hostedWorkflows.files declares workflow file(s) that do not exist: ${missing.join(", ")}`;
  for (const file of present) {
    const source = normalize(read(file));
    const credential = credentialRefusal(file, source, declaration.files[file]);
    if (credential) return credential;
    for (const [pattern, label] of RELEASE_MACHINERY) {
      if (pattern.test(source)) return `${file} runs release machinery (${label}); the released app builds, signs and uploads only through right-release on its native host`;
    }
    for (const artifact of artifacts) {
      if (artifact && source.includes(artifact)) return `${file} names the release artifact ${artifact}`;
    }
  }
  return null;
}

export function releaseArtifactPaths(config) {
  const paths = new Set();
  for (const target of Object.values(config?.targets ?? {})) {
    for (const artifact of target?.artifacts ?? []) if (typeof artifact === "string") paths.add(artifact);
    for (const key of ["archive", "ipa"]) if (typeof target?.iosPackage?.[key] === "string") paths.add(target.iosPackage[key]);
  }
  return [...paths];
}

const GATE_HOME_PRUNE_JOB_HEAD = /^\n  gate-home-prune:\n    needs: \[ci\]\n    if: \$\{\{ needs\.ci\.result == 'success' && github\.ref_name == github\.event\.repository\.default_branch && inputs\.expected_sha == github\.sha \}\}\n    runs-on: ubuntu-[0-9.]+\n    timeout-minutes: \d+\n    permissions:\n      actions: write\n    steps:\n/;
/** `@rightkit/ci`'s cache cleanup after a green run of the default branch's own tip. It deletes old caches, which takes `actions: write`, and runs no action. */
export const isGateHomePruneJob = (jobSource) => GATE_HOME_PRUNE_JOB_HEAD.test(jobSource) && !/^\s*-?\s*uses:/m.test(jobSource);

// Loader and hand-rolled validator for the per-repo `.rightgit.json` manifest.
// Mirrors the shape documented in manifest.schema.json. No ajv dependency —
// validation is plain JS so the package stays dependency-free (node builtins only).

import fs from "node:fs";
import { seedLocks } from "./seed-locks.mjs";
import path from "node:path";
import { validateCheckout } from "./checkout.mjs";
import { validateWorkflows } from "./workflows.mjs";

export const MANIFEST_FILENAME = ".rightgit.json";

export const KNOWN_LANES = Object.freeze([
  "ci",
  "swift-check",
  "qualification",
  "package-smoke",
  "release-candidate",
  "publish-npm",
  "publish-package-managers",
  "regenerate",
]);

// Lanes only the rust-hybrid profile has a template for. They are kept out of KNOWN_LANES so the node
// profile's per-lane template checks do not look for a template it does not have.
export const RUST_HYBRID_ONLY_LANES = Object.freeze(["sign-existing"]);

// Rendered filename for each lane, installed under <repo>/.github/workflows/.
export const LANE_FILENAMES = Object.freeze({
  "sign-existing": "sign-existing.yml",
  ci: "ci.yml",
  "swift-check": "swift-check.yml",
  qualification: "qualification.yml",
  "package-smoke": "package-smoke.yml",
  "release-candidate": "release-candidate.yml",
  "publish-npm": "publish-npm.yml",
  "publish-package-managers": "publish-package-managers.yml",
  regenerate: "regenerate.yml",
});

const PACKAGE_MANAGER_RE = /^(pnpm|npm|yarn)@\d+\.\d+\.\d+$/;
const TEMPLATE_VERSION_RE = /^\d+\.\d+\.\d+$/;

// F15 fix: every one of these fields is manifest (attacker-controlled)
// input that flows verbatim into a rendered workflow file via render.mjs's
// literal `${TOKEN}` substitution — render.mjs does no escaping, by design
// (it is a byte-deterministic template engine, not a YAML/expression-aware
// one). The re-validation proved a hostile `publish.homebrew.formulaName`
// containing GitHub Actions expression syntax (`${{ secrets.APPLE_... }}`)
// survived unmodified into rendered YAML, which GitHub Actions would then
// evaluate as a real expression — a workflow-expression injection, not just
// a cosmetic issue. The fix is at the INPUT boundary, not the render step:
// every manifest field that reaches a template must match a strict
// allowlist charset that cannot express `${{ }}`, backticks, `$()`,
// newlines, or any other shell/YAML/expression metacharacter — validated
// once here, so render.mjs can stay a dumb, deterministic string replacer.
const SAFE_MATRIX_VALUE_RE = /^[A-Za-z0-9][A-Za-z0-9._/*-]*$/;
const GITHUB_OWNER_RE = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$/;
const GITHUB_REPO_RE = /^[A-Za-z0-9](?:[A-Za-z0-9._-]{0,99})$/;
const HOMEBREW_FORMULA_NAME_RE = /^[A-Za-z0-9][A-Za-z0-9+_.-]*$/;
const WINGET_PACKAGE_IDENTIFIER_RE = /^[A-Za-z0-9][A-Za-z0-9-]*(?:\.[A-Za-z0-9][A-Za-z0-9-]*)+$/;

const TOP_LEVEL_KEYS = new Set([
  "schemaVersion",
  "compile",
  "lanes",
  "matrix",
  "packageManager",
  "publish",
  "templateVersion",
  "profile",
  "gate",
  "rustCache",
  "qaEvidencePath",
  "qaEvidenceRetentionDays",
  "ciAllOs",
  "ciIncremental",
  "ciSeed",
  "concurrency",
  // Removed (bogusyogi/rightkit#2053). Still listed so validateDevArtifact refuses it with the removal message
  // instead of the generic "unknown top-level field".
  "devArtifact",
  "regenerate",
  "candidate",
  "ownership",
  "swift",
  "checkout",
  "defaultBranch",
  "signExisting",
  "workflows",
]);
// Optional QA evidence upload (rust-hybrid ci only). qaEvidencePath is a safe
// relative path under $RUNNER_TEMP; it renders as `${{ runner.temp }}/<path>`.
const QA_EVIDENCE_DEFAULT_RETENTION_DAYS = 7;
const QA_EVIDENCE_MAX_RETENTION_DAYS = 90;
// Pinned to the same upload-artifact release the rust-hybrid release-candidate template uses.
export const UPLOAD_ARTIFACT_PIN = "actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4";
const GATE_PATH_RE = /^(?!.*\.\.)(?!.*\s)[A-Za-z0-9][A-Za-z0-9._/-]*$/;
// gate.path is the paths filter of the Rust-change detector only. The ci job runs the one door, `rightkit-gate --to compile`
// (class A, then every compile, lint and test scan), never the repository's own script; there are no shards or quick legs.
const GATE_KEYS = new Set(["path"]);
const gateShardIds = () => [];
const RUST_WORKSPACE_PATH_RE = /^(?:\.|(?!.*\.\.)(?!.*\s)[A-Za-z0-9][A-Za-z0-9._/-]*)$/;
const PACKAGE_SCRIPT_RE = /^[A-Za-z0-9][A-Za-z0-9:_-]*$/;
const QA_SURFACE_SCRIPT_RE = /qa-native|qa-control|dev-native|dev-inspect|test-mode/i;
const GITHUB_VARIABLE_RE = /^[A-Z][A-Z0-9_]*$/;
const RELEASE_PLATFORMS = new Set(["windows", "macos", "linux"]);
const RELEASE_ARCHITECTURES = new Set(["x86_64", "arm64"]);
const NATIVE_RUNNER_TARGETS = new Map([
  ["windows-2025", ["windows", "x86_64"]],
  ["windows-11-arm", ["windows", "arm64"]],
  ["macos-15", ["macos", "arm64"]],
  ["macos-15-intel", ["macos", "x86_64"]],
]);

// Hosted `macos-*` runners plus the self-hosted Xcode runner labels (`xcode-27`).
const MACOS_RUNNER_RE = /^(macos|xcode)-/i;

function inferredTarget(os) {
  const platform = /^windows-/i.test(os) ? "windows" : MACOS_RUNNER_RE.test(os) ? "macos" : "linux";
  return { os, platform, architecture: platform === "macos" ? "arm64" : "x86_64" };
}

function candidateTargets(candidate) {
  return Array.isArray(candidate?.targets) ? candidate.targets : (candidate?.os ?? []).map(inferredTarget);
}

/**
 * Validate a parsed manifest object against the right-git manifest contract.
 * Never throws. Returns { valid, errors }.
 */
export function validateManifest(manifest, { now = new Date() } = {}) {
  const errors = [];

  if (manifest === null || typeof manifest !== "object" || Array.isArray(manifest)) {
    return { valid: false, errors: ["manifest must be a JSON object"] };
  }

  for (const key of Object.keys(manifest)) {
    if (!TOP_LEVEL_KEYS.has(key)) errors.push(`unknown top-level field: ${key}`);
  }

  if (manifest.schemaVersion !== 1) {
    errors.push("schemaVersion must be exactly 1");
  }
  if (manifest.compile !== "github-actions-only") {
    errors.push("compile must be exactly 'github-actions-only' for public repositories");
  }

  let lanes = [];
  if (!Array.isArray(manifest.lanes) || manifest.lanes.length === 0) {
    errors.push("lanes must be a non-empty array");
  } else {
    lanes = manifest.lanes;
    const seen = new Set();
    for (const lane of lanes) {
      if (typeof lane !== "string" || !(KNOWN_LANES.includes(lane) || RUST_HYBRID_ONLY_LANES.includes(lane))) {
        errors.push(`unknown lane: ${JSON.stringify(lane)}`);
      } else if (seen.has(lane)) {
        errors.push(`duplicate lane: ${lane}`);
      } else {
        seen.add(lane);
      }
    }
  }

  if (manifest.matrix === null || typeof manifest.matrix !== "object" || Array.isArray(manifest.matrix)) {
    errors.push("matrix must be an object with os and node arrays");
  } else {
    for (const field of ["os", "node"]) {
      const value = manifest.matrix[field];
      if (!Array.isArray(value) || value.length === 0 || !value.every((v) => typeof v === "string" && SAFE_MATRIX_VALUE_RE.test(v))) {
        errors.push(
          `matrix.${field} must be a non-empty array of safe runner/version labels (letters, digits, '.', '_', '-', '/', '*' only — no expression or shell syntax)`,
        );
      }
    }
    for (const key of Object.keys(manifest.matrix)) {
      if (key !== "os" && key !== "node") errors.push(`unknown matrix field: ${key}`);
    }
  }

  if (typeof manifest.packageManager !== "string" || !PACKAGE_MANAGER_RE.test(manifest.packageManager)) {
    errors.push("packageManager must match '<pnpm|npm|yarn>@X.Y.Z'");
  }

  if (typeof manifest.templateVersion !== "string" || !TEMPLATE_VERSION_RE.test(manifest.templateVersion)) {
    errors.push("templateVersion must be a semver string 'X.Y.Z'");
  }

  const profile = manifest.profile === undefined ? "node" : manifest.profile;
  if (profile !== "node" && profile !== "rust-hybrid") errors.push("profile must be 'node' or 'rust-hybrid'");
  if (profile === "rust-hybrid") {
    if (lanes.some((lane) => lane !== "ci" && lane !== "release-candidate" && lane !== "regenerate" && lane !== "sign-existing") || !lanes.includes("ci")) {
      errors.push("profile 'rust-hybrid' requires lane 'ci' and supports optional lanes 'release-candidate', 'regenerate' and 'sign-existing'");
    }
    if (!manifest.gate || typeof manifest.gate !== "object" || Array.isArray(manifest.gate) || Object.keys(manifest.gate).some((key) => !GATE_KEYS.has(key)) || typeof manifest.gate.path !== "string" || !GATE_PATH_RE.test(manifest.gate.path)) {
      errors.push("profile 'rust-hybrid' requires gate.path with a safe relative path (gate keys: path; gate.shards and gate.quick are gone: the ci job runs the one door, rightkit-gate --to compile)");
    }
  } else {
    if (manifest.gate !== undefined) errors.push("gate is only valid for profile 'rust-hybrid'");
    if (lanes.some((lane) => RUST_HYBRID_ONLY_LANES.includes(lane))) errors.push(`lanes ${RUST_HYBRID_ONLY_LANES.map((lane) => `'${lane}'`).join(" and ")} are only valid for profile 'rust-hybrid'`);
  }

  validateCheckout(manifest.checkout, errors);
  // defaultBranch: no workflow renders a push trigger any more (GC-T25). It still names the remote ref the check job fetches for the
  // gate's merge-base rules and the branch the rust-hybrid release-candidate admission requires. Default "main".
  if (manifest.defaultBranch !== undefined
    && (typeof manifest.defaultBranch !== "string" || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(manifest.defaultBranch) || manifest.defaultBranch.includes(".."))) {
    errors.push("defaultBranch must be one safe branch name (letters, digits, '.', '_', '-'; no '/', whitespace, '..' or expression syntax)");
  }

  if (manifest.qaEvidencePath !== undefined) {
    if (profile !== "rust-hybrid") {
      errors.push("qaEvidencePath is only valid for profile 'rust-hybrid'");
    } else if (typeof manifest.qaEvidencePath !== "string" || !GATE_PATH_RE.test(manifest.qaEvidencePath)) {
      errors.push("qaEvidencePath must be a safe relative path under $RUNNER_TEMP (no '..', whitespace, leading '/', or expression syntax)");
    }
  }
  if (manifest.qaEvidenceRetentionDays !== undefined) {
    if (manifest.qaEvidencePath === undefined) {
      errors.push("qaEvidenceRetentionDays requires qaEvidencePath");
    } else if (!Number.isInteger(manifest.qaEvidenceRetentionDays) || manifest.qaEvidenceRetentionDays < 1 || manifest.qaEvidenceRetentionDays > QA_EVIDENCE_MAX_RETENTION_DAYS) {
      errors.push(`qaEvidenceRetentionDays must be an integer from 1 to ${QA_EVIDENCE_MAX_RETENTION_DAYS}`);
    }
  }

  // ciAllOs (rust-hybrid ci only): run the gate on every matrix.os runner
  // instead of one declared runner. Omitted or false keeps the single-runner ci job.
  if (manifest.ciAllOs !== undefined) {
    if (typeof manifest.ciAllOs !== "boolean") {
      errors.push("ciAllOs must be a boolean");
    } else if (manifest.ciAllOs === true && profile !== "rust-hybrid") {
      errors.push("ciAllOs is only valid for profile 'rust-hybrid'");
    }
  }

  // ciIncremental (rust-hybrid ci only): opt-in incremental Rust + DerivedData caching.
  if (manifest.ciIncremental !== undefined) {
    if (typeof manifest.ciIncremental !== "boolean") {
      errors.push("ciIncremental must be a boolean");
    } else if (manifest.ciIncremental === true && profile !== "rust-hybrid") {
      errors.push("ciIncremental is only valid for profile 'rust-hybrid'");
    }
  }

  validateCiSeed(manifest, errors, now);
  if (manifest.concurrency !== undefined) validateConcurrency(manifest, lanes, errors);
  validateDevArtifact(manifest, errors);
  validateWorkflows(manifest, errors);
  validateRegenerate(manifest, lanes, errors);
  validateSignExisting(manifest, lanes, errors);

  const rustCache = manifest.rustCache;
  if (rustCache !== undefined) {
    if (profile !== "rust-hybrid") {
      errors.push("rustCache is only valid for profile 'rust-hybrid'");
    } else if (rustCache === null || typeof rustCache !== "object" || Array.isArray(rustCache)) {
      errors.push("rustCache must be an object");
    } else {
      for (const key of Object.keys(rustCache)) {
        if (!["workspaces", "requiredForGate", "keySuffix"].includes(key)) errors.push(`unknown rustCache field: ${key}`);
      }
      if (!Array.isArray(rustCache.workspaces) || rustCache.workspaces.length === 0) {
        errors.push("rustCache.workspaces must be a non-empty array");
      } else if (rustCache.workspaces.some((value) => typeof value !== "string" || !RUST_WORKSPACE_PATH_RE.test(value))) {
        errors.push("rustCache.workspaces entries must be safe relative paths");
      } else if (new Set(rustCache.workspaces).size !== rustCache.workspaces.length) {
        errors.push("rustCache.workspaces entries must be unique");
      }
      if (rustCache.requiredForGate !== undefined && typeof rustCache.requiredForGate !== "boolean") {
        errors.push("rustCache.requiredForGate must be a boolean");
      }
      if (rustCache.keySuffix !== undefined && (typeof rustCache.keySuffix !== "string" || !RUST_CACHE_KEY_SUFFIX_RE.test(rustCache.keySuffix))) {
        errors.push("rustCache.keySuffix must be 1 to 64 characters: letters, digits, '.', '_', '-', starting with a letter or digit");
      }
    }
  }

  const candidate = manifest.candidate;
  if (candidate !== undefined) {
    if (candidate === null || typeof candidate !== "object" || Array.isArray(candidate)) {
      errors.push("candidate must be an object");
    } else {
      for (const key of Object.keys(candidate)) {
        if (!["buildScript", "checkScript", "admissionScript", "stageSummaryScript", "artifactRoot", "os", "targets", "signWindows", "signMacos", "releaseChain", "devQualification"].includes(key)) errors.push(`unknown candidate field: ${key}`);
      }
      // The sealed, signed candidate must be QA-free (@rightkit/release refuses
      // these surfaces in any release tier). The manifest only carries script
      // names, not the build command's features, so this can only catch a
      // script NAMED after a QA surface; the real check stays in @rightkit/release.
      for (const key of ["buildScript", "checkScript"]) {
        if (typeof candidate[key] === "string" && QA_SURFACE_SCRIPT_RE.test(candidate[key])) {
          errors.push(`candidate.${key} '${candidate[key]}' names a QA surface (qa-native, qa-control, dev-native, dev-inspect or test-mode); the signed candidate must be QA-free`);
        }
      }
      if (candidate.devQualification !== undefined) {
        errors.push("candidate.devQualification was removed: there is one build (GATE-CONTRACT GC-A15); the release-candidate lane's own candidate, check and installed-qualification stages are the only qualification (bogusyogi/rightkit#2053)");
      }
      // admissionScript & stageSummaryScript are required for EVERY release-candidate
      // lane, not just signed/full-releaseChain ones: the tag-last workflow's
      // `admission` job (dispatch-envelope validation) and the `candidate` job's
      // stage-summary init/finalize steps are unconditional parts of the rendered
      // template, independent of candidate.signWindows/signMacos/releaseChain. If
      // either script were only required inside the optional releaseChain object,
      // an unsigned release-candidate manifest (no releaseChain at all) would still
      // render those unconditional steps with an unresolved script name.
      for (const key of ["buildScript", "checkScript", "admissionScript", "stageSummaryScript"]) {
        if (typeof candidate[key] !== "string" || !PACKAGE_SCRIPT_RE.test(candidate[key])) {
          errors.push(`candidate.${key} must be one safe package script name`);
        }
      }
      if (typeof candidate.artifactRoot !== "string" || !GATE_PATH_RE.test(candidate.artifactRoot)) {
        errors.push("candidate.artifactRoot must be one safe relative path");
      }
      if (!Array.isArray(candidate.os) || candidate.os.length === 0 || candidate.os.some((value) => typeof value !== "string" || !SAFE_MATRIX_VALUE_RE.test(value))) {
        errors.push("candidate.os must be a non-empty array of safe runner labels");
      } else if (candidate.targets === undefined && candidate.os.some((value) => !manifest.matrix?.os?.includes(value))) {
        errors.push("candidate.os entries must also exist in matrix.os");
      }
      if (candidate.targets !== undefined) {
        if (!Array.isArray(candidate.targets) || candidate.targets.length === 0) {
          errors.push("candidate.targets must be a non-empty array");
        } else {
          const targetKeys = new Set();
          for (const target of candidate.targets) {
            if (target === null || typeof target !== "object" || Array.isArray(target)) {
              errors.push("candidate.targets entries must be objects");
              continue;
            }
            if (Object.keys(target).some((key) => !["os", "platform", "architecture"].includes(key))) errors.push("candidate.targets entries may only contain os, platform, architecture");
            if (typeof target.os !== "string" || !SAFE_MATRIX_VALUE_RE.test(target.os)) errors.push("candidate.targets[].os must be a safe runner label");
            if (!RELEASE_PLATFORMS.has(target.platform)) errors.push("candidate.targets[].platform must be windows, macos, or linux");
            if (!RELEASE_ARCHITECTURES.has(target.architecture)) errors.push("candidate.targets[].architecture must be x86_64 or arm64");
            const nativeTarget = NATIVE_RUNNER_TARGETS.get(target.os);
            if (nativeTarget && (target.platform !== nativeTarget[0] || target.architecture !== nativeTarget[1])) {
              errors.push(`candidate.targets[] must declare ${target.os} as ${nativeTarget[0]}/${nativeTarget[1]}`);
            }
            if ((target.platform === "windows" && !/^windows-/i.test(target.os)) || (target.platform === "macos" && !MACOS_RUNNER_RE.test(target.os))) {
              errors.push("candidate.targets[].os must match its Windows or macOS platform");
            }
            const targetKey = `${target.os}|${target.platform}|${target.architecture}`;
            if (targetKeys.has(targetKey)) errors.push("candidate.targets entries must be unique");
            targetKeys.add(targetKey);
          }
          const targetOs = new Set(candidate.targets.map((target) => target?.os));
          if (candidate.os.some((os) => !targetOs.has(os)) || targetOs.size !== new Set(candidate.os).size || candidate.os.length !== new Set(candidate.os).size) {
            errors.push("candidate.os must contain exactly candidate.targets runner labels");
          }
        }
      }
      const targets = candidateTargets(candidate);
      if (candidate.signWindows !== undefined && typeof candidate.signWindows !== "boolean") {
        errors.push("candidate.signWindows must be a boolean");
      }
      if (candidate.signWindows === true && targets.filter((target) => target?.platform === "windows").length === 0) {
        errors.push("candidate.signWindows requires at least one Windows target");
      }
      if (candidate.signMacos !== undefined && typeof candidate.signMacos !== "boolean") {
        errors.push("candidate.signMacos must be a boolean");
      }
      if (candidate.signMacos === true && targets.filter((target) => target?.platform === "macos").length === 0) {
        errors.push("candidate.signMacos requires at least one macOS target");
      }
      if ((candidate.signWindows === true || candidate.signMacos === true) && manifest.matrix?.node?.length !== 1) {
        errors.push("candidate signing requires exactly one matrix.node version");
      }
      if (candidate.releaseChain !== undefined) {
        const chain = candidate.releaseChain;
        // admissionScript & stageSummaryScript live on candidate directly (see
        // above) — the full signed release chain adds evidenceVerificationScript
        // (runs before publish, verifying aggregated same-run evidence) plus the
        // finalize/qualify/publish scripts.
        const allowedChainKeys = ["evidenceVerificationScript", "windowsFinalizeScript", "macosFinalizeScript", "installedQualificationScript", "publishScript", "qualificationRunnerVariable", "publishSecrets", "environments"];
        if (chain === null || typeof chain !== "object" || Array.isArray(chain)) {
          errors.push("candidate.releaseChain must be an object");
        } else {
          for (const key of Object.keys(chain)) {
            if (!allowedChainKeys.includes(key)) errors.push(`unknown candidate.releaseChain field: ${key}`);
          }
          for (const key of ["evidenceVerificationScript", "windowsFinalizeScript", "installedQualificationScript", "publishScript"]) {
            if (typeof chain[key] !== "string" || !PACKAGE_SCRIPT_RE.test(chain[key])) {
              errors.push(`candidate.releaseChain.${key} must be one safe package script name`);
            }
          }
          if (chain.macosFinalizeScript !== undefined && (typeof chain.macosFinalizeScript !== "string" || !PACKAGE_SCRIPT_RE.test(chain.macosFinalizeScript))) {
          if (chain.environments !== undefined) {
            const environments = chain.environments;
            if (environments === null || typeof environments !== "object" || Array.isArray(environments)) {
              errors.push("candidate.releaseChain.environments must be an object");
            } else {
              for (const key of Object.keys(environments)) {
                if (!["signing", "qualification", "publication"].includes(key)) errors.push(`unknown candidate.releaseChain.environments field: ${key}`);
                else if (typeof environments[key] !== "string" || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,62}$/.test(environments[key])) {
                  errors.push(`candidate.releaseChain.environments.${key} must be one safe GitHub environment name`);
                }
              }
            }
          }
            errors.push("candidate.releaseChain.macosFinalizeScript must be one safe package script name");
          }
          if (typeof chain.qualificationRunnerVariable !== "string" || !GITHUB_VARIABLE_RE.test(chain.qualificationRunnerVariable)) {
            errors.push("candidate.releaseChain.qualificationRunnerVariable must be one uppercase GitHub variable name");
          }
          if (chain.publishSecrets !== undefined && (!Array.isArray(chain.publishSecrets) || new Set(chain.publishSecrets).size !== chain.publishSecrets.length || chain.publishSecrets.some((value) => typeof value !== "string" || !GITHUB_VARIABLE_RE.test(value)))) {
            errors.push("candidate.releaseChain.publishSecrets must be unique uppercase GitHub secret names");
          }
          if (candidate.signWindows !== true) errors.push("candidate.releaseChain requires candidate.signWindows=true");
          if (targets.filter((target) => target?.platform === "windows").length !== 1 || targets.filter((target) => target?.platform === "macos").length > 1) {
            errors.push("candidate.releaseChain requires at most one target per signing platform; multi-target aggregation is not supported");
          }
          if (candidate.signMacos === true && !chain.macosFinalizeScript) errors.push("candidate.releaseChain with candidate.signMacos=true requires macosFinalizeScript");
          if (chain.macosFinalizeScript && candidate.signMacos !== true) errors.push("candidate.releaseChain.macosFinalizeScript requires candidate.signMacos=true");
        }
      }
    }
  }
  if (profile === "rust-hybrid" && lanes.includes("release-candidate") && candidate === undefined) {
    errors.push("rust-hybrid release-candidate lane requires candidate { buildScript, checkScript, artifactRoot }");
  }

  if (manifest.ownership !== undefined) {
    if (!manifest.ownership || typeof manifest.ownership !== "object" || Array.isArray(manifest.ownership)
      || Object.keys(manifest.ownership).some((key) => key !== "roots")) {
      errors.push("ownership must be an object containing only roots");
    } else if (!Array.isArray(manifest.ownership.roots) || manifest.ownership.roots.length === 0
      || manifest.ownership.roots.some((root) => typeof root !== "string" || (root !== "." && !/^(?!.*\.\.)(?!.*\\)(?!.*\s)[A-Za-z0-9][A-Za-z0-9._/-]*$/.test(root)) || root.startsWith("/"))) {
      errors.push("ownership.roots must contain safe, non-empty repository-relative paths");
    } else if (new Set(manifest.ownership.roots).size !== manifest.ownership.roots.length) {
      errors.push("ownership.roots must not contain duplicates");
    }
  }
  if (manifest.swift !== undefined) validateSwift(manifest, lanes, errors);
  if (lanes.includes("swift-check") && manifest.swift?.check === undefined) errors.push("lane 'swift-check' requires swift.check");
  if (profile !== "rust-hybrid" && candidate !== undefined) {
    errors.push("candidate is only valid for profile 'rust-hybrid'");
  }

  const publish = manifest.publish;
  if (publish !== undefined) {
    if (publish === null || typeof publish !== "object" || Array.isArray(publish)) {
      errors.push("publish must be an object");
    } else {
      for (const key of Object.keys(publish)) {
        if (!["npm", "homebrew", "winget"].includes(key)) errors.push(`unknown publish field: ${key}`);
      }
      if (publish.npm !== undefined) {
        const npm = publish.npm;
        if (npm === null || typeof npm !== "object") {
          errors.push("publish.npm must be an object");
        } else {
          if (npm.oidc !== true) errors.push("publish.npm.oidc must be true (I2: OIDC is the only publish credential)");
          if (typeof npm.provenance !== "boolean") errors.push("publish.npm.provenance must be a boolean");
        }
      }
      if (publish.homebrew !== undefined) {
        const hb = publish.homebrew;
        if (hb === null || typeof hb !== "object") {
          errors.push("publish.homebrew must be an object");
        } else {
          const tapMatch = typeof hb.tap === "string" ? /^([^/]+)\/([^/]+)$/.exec(hb.tap) : null;
          if (!tapMatch || !GITHUB_OWNER_RE.test(tapMatch[1]) || !GITHUB_REPO_RE.test(tapMatch[2])) {
            errors.push(
              "publish.homebrew.tap must be 'owner/repo' using GitHub-safe characters only (letters, digits, '-', '_', '.' — no expression or shell syntax)",
            );
          }
          if (typeof hb.formulaName !== "string" || !HOMEBREW_FORMULA_NAME_RE.test(hb.formulaName)) {
            errors.push(
              "publish.homebrew.formulaName must be a Homebrew-safe identifier (letters, digits, '+', '_', '.', '-' only — no expression or shell syntax)",
            );
          }
        }
      }
      if (publish.winget !== undefined) {
        const wg = publish.winget;
        if (wg === null || typeof wg !== "object" || typeof wg.packageIdentifier !== "string" || !WINGET_PACKAGE_IDENTIFIER_RE.test(wg.packageIdentifier)) {
          errors.push(
            "publish.winget.packageIdentifier must be a dotted WinGet-safe identifier, e.g. 'Publisher.Package' (letters, digits, '-', '.' only — no expression or shell syntax)",
          );
        }
      }
    }
  }

  if (lanes.includes("publish-npm")) {
    if (!publish || !publish.npm) {
      errors.push("lane 'publish-npm' requires publish.npm { oidc: true, provenance }");
    }
  }

  if (lanes.includes("publish-package-managers")) {
    if (!publish || !publish.homebrew) {
      errors.push("lane 'publish-package-managers' requires publish.homebrew { tap, formulaName }");
    }
    if (!publish || !publish.winget) {
      errors.push("lane 'publish-package-managers' requires publish.winget { packageIdentifier }");
    }
  }

  return { valid: errors.length === 0, errors };
}

/**
 * Read and validate `<repoPath>/.rightgit.json`.
 * Never throws — returns a typed result: { ok, manifest, errors, path }.
 */
export function loadManifest(repoPath) {
  const manifestPath = path.join(repoPath, MANIFEST_FILENAME);
  let raw;
  try {
    raw = fs.readFileSync(manifestPath, "utf8");
  } catch (error) {
    return { ok: false, manifest: null, errors: [`cannot read ${manifestPath}: ${error.message}`], path: manifestPath };
  }

  let manifest;
  try {
    manifest = JSON.parse(raw);
  } catch (error) {
    return { ok: false, manifest: null, errors: [`invalid JSON in ${manifestPath}: ${error.message}`], path: manifestPath };
  }

  const { valid, errors } = validateManifest(manifest);
  if (!valid) {
    return { ok: false, manifest, errors, path: manifestPath };
  }
  return { ok: true, manifest, errors: [], path: manifestPath };
}

export function parsePackageManager(spec) {
  const match = /^(pnpm|npm|yarn)@(\d+\.\d+\.\d+)$/.exec(spec);
  if (!match) throw new Error(`invalid packageManager spec: ${spec}`);
  const [, name, version] = match;
  const installCommand = {
    pnpm: "pnpm install --frozen-lockfile",
    npm: "npm ci",
    yarn: "yarn install --frozen-lockfile",
  }[name];
  const runPrefix = { pnpm: "pnpm run", npm: "npm run", yarn: "yarn run" }[name];
  const setup = {
    pnpm: `      - uses: pnpm/action-setup@ea17c68df8912ef543352723c149a84f56e3d413 # v6.1.0\n        with:\n          version: ${version}`,
    npm: "",
    yarn: `      - run: corepack enable && corepack prepare yarn@${version} --activate`,
  }[name];
  return { name, version, installCommand, runPrefix, setup };
}

function yamlFlowStringList(values) {
  return `[${values.map((v) => JSON.stringify(String(v))).join(", ")}]`;
}

function candidateMatrix(manifest) {
  const entries = [];
  for (const target of candidateTargets(manifest.candidate ?? { os: manifest.matrix.os })) {
    for (const node of manifest.matrix.node) entries.push({ ...target, node, targetTriple: targetTriple(target) });
  }
  return [
    "        include:",
    ...entries.flatMap((entry) => [
      `          - os: ${JSON.stringify(entry.os)}`,
      `            node: ${JSON.stringify(entry.node)}`,
      `            platform: ${JSON.stringify(entry.platform)}`,
      `            architecture: ${JSON.stringify(entry.architecture)}`,
      `            targetTriple: ${JSON.stringify(entry.targetTriple)}`,
    ]),
  ].join("\n");
}

function targetTriple(target) {
  const rustArchitecture = target.architecture === "arm64" ? "aarch64" : target.architecture;
  if (target.platform === "windows") return `${rustArchitecture}-pc-windows-msvc`;
  if (target.platform === "macos") return `${rustArchitecture}-apple-darwin`;
  return `${rustArchitecture}-unknown-linux-gnu`;
}

function signingMatrix(manifest, platform) {
  const node = String(manifest.matrix.node[0]);
  const entries = candidateTargets(manifest.candidate)
    .filter((target) => target.platform === platform)
    .map((target) => ({ ...target, node, targetTriple: targetTriple(target) }));
  return [
    "        include:",
    ...entries.flatMap((entry) => [
      `          - os: ${JSON.stringify(entry.os)}`,
      `            platform: ${JSON.stringify(entry.platform)}`,
      `            architecture: ${JSON.stringify(entry.architecture)}`,
      `            targetTriple: ${JSON.stringify(entry.targetTriple)}`,
      `            node: ${JSON.stringify(entry.node)}`,
    ]),
  ].join("\n");
}

const AZURE_LOGIN_SHA = "7ddb5af1ef8758cf1353cf3b42f940aee27ba21c"; // v3
export const DOWNLOAD_ARTIFACT_SHA = "d3f86a106a0bac45b974a628896c90dbdf5c8093"; // v4.3.0
const UPLOAD_ARTIFACT_SHA = "ea165f8d65b6e75b540449e92b4886f43607fa02"; // v4
const ARTIFACT_SIGNING_CLIENT_VERSION = "1.0.128";
const ARTIFACT_SIGNING_CLIENT_SHA256 = "74BD7D27E6CE1051409C38D9B46BC8DF0400ECD643D51FFBF2AC00869061E40B";
const WINDOWS_SDK_BUILD_TOOLS_VERSION = "10.0.26100.4188";
const WINDOWS_SDK_BUILD_TOOLS_SHA256 = "180DEB372659029864C10A0C04787833234D64AACD1D2C0661D2C00295D8E022";

// Signing and publication credentials must be reachable behind distinct
// protected environments, so a job that may sign cannot also publish. Products
// opt in per environment; absent configuration keeps the single `release`
// environment they use today, so enabling the split cannot strand secrets.
function releaseEnvironment(manifest, role) {
	const configured = manifest?.candidate?.releaseChain?.environments?.[role];
	return typeof configured === "string" && configured.length > 0 ? configured : "release";
}

// Retention of the artifact the sign-existing lane uploads.
const SIGN_EXISTING_RETENTION_DAYS = 7;
const SAFE_ARCHIVE_PATH_RE = /^(?!.*\.\.)[A-Za-z0-9][A-Za-z0-9._/ -]*$/;
const CACHE_ACTION_PIN = "actions/cache@0400d5f644dc74513175e3cd8d07132dd4860809 # v4.2.4";

// The regenerate lane is manual-only: it runs `regenerate.script`, checks the
// result, and opens a pull request from a right-git/regenerate-<run> branch.
// It never writes to the default branch.
function validateRegenerate(manifest, lanes, errors) {
  const regenerate = manifest.regenerate;
  const hasLane = Array.isArray(lanes) && lanes.includes("regenerate");
  if (regenerate === undefined) {
    if (hasLane) errors.push("lane 'regenerate' requires regenerate { script }");
    return;
  }
  if (regenerate === null || typeof regenerate !== "object" || Array.isArray(regenerate)) {
    errors.push("regenerate must be an object");
    return;
  }
  if (!hasLane) errors.push("regenerate requires lane 'regenerate'");
  for (const key of Object.keys(regenerate)) {
    if (key !== "script") errors.push(`unknown regenerate field: ${key}`);
  }
  if (typeof regenerate.script !== "string" || !PACKAGE_SCRIPT_RE.test(regenerate.script)) {
    errors.push("regenerate.script must be a package.json script name (letters, digits, ':', '_', '-')");
  }
}

// The sign-existing lane (rust-hybrid, Orthic-Labs/rightkit#257) is manual-only: it verifies an already-qualified
// artifact of another run of this repository and signs it per file with right-release sign-mac-files. It never builds.
const SIGN_EXISTING_ENVIRONMENT_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/;

function validateSignExisting(manifest, lanes, errors) {
  const sign = manifest.signExisting;
  const hasLane = Array.isArray(lanes) && lanes.includes("sign-existing");
  if (sign === undefined) {
    if (hasLane) errors.push("lane 'sign-existing' requires signExisting { macSignManifest, macPayloadMetadata }");
    return;
  }
  if (sign === null || typeof sign !== "object" || Array.isArray(sign)) {
    errors.push("signExisting must be an object");
    return;
  }
  if (!hasLane) errors.push("signExisting requires lane 'sign-existing'");
  for (const key of Object.keys(sign)) {
    if (!["macSignManifest", "macPayloadMetadata", "environment"].includes(key)) errors.push(`unknown signExisting field: ${key}`);
  }
  if (typeof sign.macSignManifest !== "string" || !GATE_PATH_RE.test(sign.macSignManifest)) errors.push("signExisting.macSignManifest must be a safe repository-relative path to a sign manifest JSON");
  if (typeof sign.macPayloadMetadata !== "string" || !SAFE_ARCHIVE_PATH_RE.test(sign.macPayloadMetadata)) errors.push("signExisting.macPayloadMetadata must be a safe path inside the artifact archive");
  if (sign.environment !== undefined && (typeof sign.environment !== "string" || !SIGN_EXISTING_ENVIRONMENT_RE.test(sign.environment))) errors.push("signExisting.environment must be one safe environment name (letters, digits, '.', '_', '-')");
  if (!Array.isArray(manifest.matrix?.os) || !manifest.matrix.os.some((runner) => typeof runner === "string" && MACOS_RUNNER_RE.test(runner))) errors.push("signExisting needs a macOS runner (macos-* or xcode-*) in matrix.os");
}

// swift.privatePackages (ci, qualification, release-candidate and regenerate lanes;
// the sign-existing lane never carries them): read access to private Swift package
// mirrors from a public repository's CI. The secret is a GitHub Actions secret
// name; the token value never appears in the rendered workflow.
const SWIFT_PRIVATE_MAX_ENTRIES = 4;
// Lanes whose workflows carry the configure and cleanup steps. package-smoke,
// publish-npm and publish-package-managers never do (clean-room or credentialed jobs).
const SWIFT_PRIVATE_LANES = ["ci", "qualification", "release-candidate", "regenerate", "swift-check"];
const SWIFT_PRIVATE_HOST_RE = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,62})(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,62}))*$/;

function isSwiftPrivateSecretName(value) {
  return typeof value === "string" && /^[A-Za-z_][A-Za-z0-9_]{0,99}$/.test(value) && !/^github_/i.test(value);
}

// All fields reach shell/YAML literally: reject expressions, whitespace, traversal and option syntax.
function validateSwiftCheck(check, lanes, errors) {
  if (check === null || typeof check !== "object" || Array.isArray(check)) {
    errors.push("swift.check must be an object");
    return;
  }
  const fields = ["runner", "xcodeVersion", "projectDirectory", "spec", "project", "scheme", "xcodegenVersion"];
  for (const key of Object.keys(check)) if (!fields.includes(key)) errors.push(`unknown swift.check field: ${key}`);
  if (!lanes.includes("swift-check")) errors.push("swift.check requires lane 'swift-check'");
  if (!["macos-15", "macos-15-intel", "macos-26"].includes(check.runner)) errors.push("swift.check.runner must be a pinned GitHub-hosted macOS runner: macos-15, macos-15-intel or macos-26");
  for (const key of ["xcodeVersion", "xcodegenVersion"]) {
    const pattern = key === "xcodegenVersion" ? /^\d+\.\d+\.\d+$/ : /^\d+\.\d+(?:\.\d+)?$/;
    if (typeof check[key] !== "string" || !pattern.test(check[key])) errors.push(`swift.check.${key} must be an exact numeric version`);
  }
  if (typeof check.projectDirectory !== "string" || !RUST_WORKSPACE_PATH_RE.test(check.projectDirectory)) errors.push("swift.check.projectDirectory must be a safe relative directory or '.'");
  for (const [key, extension] of [["spec", /\.ya?ml$/], ["project", /\.xcodeproj$/]]) {
    if (typeof check[key] !== "string" || !GATE_PATH_RE.test(check[key]) || !extension.test(check[key])) errors.push(`swift.check.${key} must be a safe relative ${key === "spec" ? "YAML spec" : "xcodeproj"} path`);
  }
  if (typeof check.scheme !== "string" || !/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(check.scheme)) errors.push("swift.check.scheme must be one safe scheme name");
}

function validateSwift(manifest, lanes, errors) {
  const swift = manifest.swift;
  if (swift === null || typeof swift !== "object" || Array.isArray(swift)) {
    errors.push("swift must be an object");
    return;
  }
  for (const key of Object.keys(swift)) {
    if (key !== "privatePackages" && key !== "check") errors.push(`unknown swift field: ${key}`);
  }
  if (swift.check !== undefined) validateSwiftCheck(swift.check, lanes, errors);
  if (swift.privatePackages === undefined && swift.check !== undefined) return;
  const entries = swift.privatePackages;
  if (!Array.isArray(entries) || entries.length === 0 || entries.length > SWIFT_PRIVATE_MAX_ENTRIES) {
    errors.push(`swift.privatePackages must be an array of 1 to ${SWIFT_PRIVATE_MAX_ENTRIES} { host, secret } entries`);
    return;
  }
  const hosts = new Set();
  entries.forEach((entry, index) => {
    if (entry === null || typeof entry !== "object" || Array.isArray(entry) || Object.keys(entry).some((key) => key !== "host" && key !== "secret")) {
      errors.push(`swift.privatePackages[${index}] must be an object with only host and secret`);
      return;
    }
    if (typeof entry.host !== "string" || !SWIFT_PRIVATE_HOST_RE.test(entry.host)) {
      errors.push(`swift.privatePackages[${index}].host must be a bare host name such as github.com`);
    } else if (hosts.has(entry.host)) {
      errors.push(`swift.privatePackages host must be unique: ${entry.host}`);
    } else {
      hosts.add(entry.host);
    }
    if (!isSwiftPrivateSecretName(entry.secret)) {
      errors.push(`swift.privatePackages[${index}].secret must be a GitHub Actions secret name (letters, digits, '_'; not starting with a digit or GITHUB_)`);
    }
  });
  if (!Array.isArray(lanes) || !lanes.some((lane) => SWIFT_PRIVATE_LANES.includes(lane))) {
    errors.push(`swift.privatePackages requires one of the lanes ${SWIFT_PRIVATE_LANES.map((lane) => `'${lane}'`).join(", ")} (the steps render into those workflows)`);
  }
}

// devArtifact was removed (bogusyogi/rightkit#2053, GATE-CONTRACT GC-A15): there is one build. A manifest that still
// carries it is refused, never ignored.
const DEV_ARTIFACT_REMOVED_MESSAGE = "devArtifact was removed: there is one build (GATE-CONTRACT GC-A15); use the release-candidate lane for a signed, notarized build (bogusyogi/rightkit#2053)";

function validateDevArtifact(manifest, errors) {
  if (manifest.devArtifact !== undefined) errors.push(DEV_ARTIFACT_REMOVED_MESSAGE);
}

// concurrency.mainPushes: "queue" stops default-branch dispatches from cancelling each other (the key keeps its name:
// a default-branch push was the run it described, and GC-T25 made the gate's dispatch on the default branch its successor).
// Dispatches on any other ref are grouped by the commit they qualify (inputs.expected_sha), so a retry of one commit cancels
// its older run and a different commit's qualification is never cancelled by it.
const CONCURRENCY_MAIN_PUSHES = ["cancel", "queue"];
const CI_CANCEL_MAIN_QUEUE_EXPRESSION = "${{ github.ref_name != github.event.repository.default_branch }}";
const CI_GROUP_PER_REF = "${{ github.workflow }}-${{ github.ref_name == github.event.repository.default_branch && github.ref || inputs.expected_sha }}";
const CI_GROUP_PER_SHA = "${{ github.workflow }}-${{ inputs.expected_sha }}";
// A default-branch dispatch gets a group of its own (never queued or cancelled at workflow level, so its
// `supersede` job always runs); every other ref groups by the commit it qualifies.
const CI_GROUP_SUPERSEDE = "${{ github.workflow }}-${{ github.ref_name == github.event.repository.default_branch && github.run_id || inputs.expected_sha }}";
const SUPERSEDE_SCRIPT_PATH = new URL("./supersede.mjs", import.meta.url);
const SUPERSEDE_HEREDOC_END = "RIGHT_GIT_SUPERSEDE_EOF";

/**
 * The `ci` (rust-hybrid) / `test` (node) job's own concurrency group. Default-branch dispatches share one
 * group per matrix leg with cancel-in-progress false, so a newer run waits for an older run that
 * `supersede` chose to keep: never two runs in progress. Dispatches on any other ref get a group unique to the
 * run, so they are not serialised against the default branch.
 */
function ciJobConcurrency(manifest = {}) {
  // With gate.shards every leg is its own concurrency slot (the shard id joins os and node).
  if (gateShardIds(manifest).length > 0) {
    return [
      "    concurrency:",
      "      group: ${{ github.ref_name == github.event.repository.default_branch && format('{0}-main-{1}-{2}-{3}', github.workflow, matrix.os, matrix.node, matrix.shard) || format('{0}-{1}-{2}-{3}-{4}-{5}', github.workflow, github.run_id, github.run_attempt, matrix.os, matrix.node, matrix.shard) }}",
      "      cancel-in-progress: false",
      "",
    ].join("\n");
  }
  return [
    "    concurrency:",
    "      group: ${{ github.ref_name == github.event.repository.default_branch && format('{0}-main-{1}-{2}', github.workflow, matrix.os, matrix.node) || format('{0}-{1}-{2}-{3}-{4}', github.workflow, github.run_id, github.run_attempt, matrix.os, matrix.node) }}",
    "      cancel-in-progress: false",
    "",
  ].join("\n");
}

/**
 * The `supersede` job: the only job in a managed workflow with `actions: write`. It runs the shipped
 * supersede.mjs (embedded verbatim; pure decision function tested in supersede.test.mjs) and cancels
 * older dispatched runs of this workflow on the default branch ref that only just started or are already failing.
 * `right-git-ci-only` in @rightkit/release accepts `actions: write` only in this exact job shape.
 */
function supersedeJob(manifest) {
  const concurrency = manifest.concurrency ?? {};
  const script = fs.readFileSync(SUPERSEDE_SCRIPT_PATH, "utf8").replace(/\r\n?/g, "\n").replace(/\n+$/, "");
  const indent = (text) => text.split("\n").map((line) => (line === "" ? "" : `          ${line}`)).join("\n");
  return [
    "  supersede:",
    "    needs: [private-repo-guard]",
    "    if: ${{ github.event_name == 'workflow_dispatch' && github.ref_name == github.event.repository.default_branch }}",
    "    runs-on: ubuntu-24.04",
    "    timeout-minutes: 5",
    "    permissions:",
    "      contents: read",
    "      actions: write",
    "    steps:",
    "      - name: Cancel superseded runs that only just started or are failing",
    "        shell: bash",
    "        env:",
    "          GH_TOKEN: ${{ github.token }}",
    `          RIGHT_GIT_GRACE_FRACTION: "${concurrency.graceFraction ?? 0.7}"`,
    `          RIGHT_GIT_MEDIAN_WINDOW: "${concurrency.medianWindow ?? 10}"`,
    "        run: |",
    "          set -euo pipefail",
    `          cat > "$RUNNER_TEMP/supersede.mjs" <<'${SUPERSEDE_HEREDOC_END}'`,
    indent(script),
    `          ${SUPERSEDE_HEREDOC_END}`,
    '          node "$RUNNER_TEMP/supersede.mjs"',
    "",
  ].join("\n");
}
// rustCache.keySuffix: charset-checked before it reaches the rendered `key` input.
const RUST_CACHE_KEY_SUFFIX_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;

function validateConcurrency(manifest, lanes, errors) {
  const concurrency = manifest.concurrency;
  if (concurrency === null || typeof concurrency !== "object" || Array.isArray(concurrency)) {
    errors.push("concurrency must be an object");
    return;
  }
  for (const key of Object.keys(concurrency)) {
    if (!["mainPushes", "reason", "graceFraction", "medianWindow"].includes(key)) errors.push(`unknown concurrency field: ${key}`);
  }
  if (concurrency.graceFraction !== undefined
    && !(typeof concurrency.graceFraction === "number" && concurrency.graceFraction > 0 && concurrency.graceFraction <= 1)) {
    errors.push("concurrency.graceFraction must be a number above 0 and at most 1");
  }
  if (concurrency.medianWindow !== undefined
    && !(Number.isInteger(concurrency.medianWindow) && concurrency.medianWindow >= 1 && concurrency.medianWindow <= 100)) {
    errors.push("concurrency.medianWindow must be an integer from 1 to 100");
  }
  if (concurrency.mainPushes === "queue" && (concurrency.graceFraction !== undefined || concurrency.medianWindow !== undefined)) {
    errors.push("concurrency.graceFraction and concurrency.medianWindow apply only to the default supersede rule, not mainPushes 'queue'");
  }
  if (concurrency.mainPushes !== undefined && !CONCURRENCY_MAIN_PUSHES.includes(concurrency.mainPushes)) {
    errors.push("concurrency.mainPushes must be 'cancel' or 'queue'");
  }
  if (concurrency.mainPushes === "queue") {
    if (typeof concurrency.reason !== "string" || concurrency.reason.trim() === "") {
      errors.push("concurrency.mainPushes 'queue' requires a non-empty concurrency.reason");
    } else if (/[\r\n\u0085\u2028\u2029]/.test(concurrency.reason)) {
      errors.push("concurrency.reason must be a single line");
    }
  } else if (concurrency.reason !== undefined) {
    errors.push("concurrency.reason is only allowed with concurrency.mainPushes 'queue'");
  }
  if (!Array.isArray(lanes) || !lanes.includes("ci")) {
    errors.push("concurrency requires lane 'ci' (it sets the ci workflow's concurrency)");
  }
}

/**
 * rustCache.keySuffix as the Swatinem/rust-cache `key` input: `<lane>-<suffix>`.
 * Returns "" when unset, so unopted renders stay byte-identical. rust-cache
 * never re-saves on an exact key hit; changing the suffix produces a new key,
 * so the next run on the default branch saves a fresh entry.
 */
function rustCacheKeyLine(manifest, lane) {
  const suffix = manifest.rustCache?.keySuffix;
  return suffix === undefined ? "" : `          key: ${lane}-${suffix}`;
}

/**
 * The ci job caches the engine's reported reusable paths (orthic#36 item 139, D05/D06).
 *
 * Cargo intermediates, source identities and unit-use records have account scope; final outputs, source copies,
 * cache records and artifacts belong to the request's private GATE_HOME. Ask the pinned engine for both sets:
 * a cache of only GATE_HOME/cargo-build would miss the actual compiler directory. Keep source copies and indexes
 * under builds too, to preserve mtimes. Never cache the floor, process locks or live-use pins.
 * - restore the newest entry of the same OS, gate commit and toolchain;
 * - with `ciIncremental`, a miss stops the job and says why (D15), unless an owner-approved seeding run dispatched
 *   ci.yml with seed_rust_cache; without it a miss builds cold, as a rust-cache miss did;
 * - save under a per-run key only after the job succeeded, only on a dispatch of the default branch that builds that
 *   branch's own tip, and only when the run compiled something; a failed or stopped job saves nothing (item 137);
 * - a separate job then deletes the older entries of that OS, gate commit and toolchain, so the repository holds one
 *   entry each (Legion's target was about 2 GB per OS, 7572424836) instead of one per run.
 * No lane names a compiler wrapper: the gate's stand-in is the only one (RustRight STANDARD.md W1).
 */
// Shared by the rendered workflow and its real hosted cache witness. No OS
// cache-root formula belongs here: only the engine chooses those paths.
export function gateCachePaths(paths, pathApi = path) {
  const selected = ["cache_dir", "artifacts_dir", "builds_dir", "build_dir", "local_identities_file", "unit_use_dir"];
  const excluded = ["compile_lane_lock", "shared_retention_lock", "shared_usage_dir"];
  const required = [...selected, ...excluded, "home", "shared_root"], clean = {};
  for (const key of required) {
    const value = paths?.[key];
    if (typeof value !== "string" || !pathApi.isAbsolute(value) || /[\r\n\0*?\[\]{}!]/.test(value)) throw new Error(`gate paths: ${key} must be one absolute, literal path`);
    clean[key] = pathApi.normalize(value);
  }
  const contains = (parent, child) => {
    const rel = pathApi.relative(parent, child);
    return rel === "" || rel !== ".." && !rel.startsWith(".." + pathApi.sep) && !pathApi.isAbsolute(rel);
  };
  for (const key of selected) {
    const scope = ["cache_dir", "artifacts_dir", "builds_dir"].includes(key) ? clean.home : clean.shared_root;
    if (clean[key] === scope || !contains(scope, clean[key])) throw new Error(`gate paths: ${key} is outside its reported scope`);
    for (const forbidden of [...excluded.map((name) => clean[name]), pathApi.join(clean.home, "floor.json")]) {
      if (contains(clean[key], forbidden)) throw new Error(`gate paths: ${key} would cache a lock, live-use pin or floor`);
    }
  }
  for (const [index, key] of selected.entries()) for (const other of selected.slice(index + 1)) {
    if (contains(clean[key], clean[other]) || contains(clean[other], clean[key])) throw new Error(`gate paths: ${key} overlaps ${other}`);
  }
  return Object.fromEntries(selected.map((key) => [key, clean[key].split(pathApi.sep).join("/")]));
}

export const GATE_CACHE_PATHS_SCRIPT = [
  'const fs = require("node:fs");',
  'const path = require("node:path");',
  'const { execFileSync } = require("node:child_process");',
  `const select = (${gateCachePaths.toString()});`,
  'if (!path.isAbsolute(process.env.RK_GATE ?? "")) throw new Error("RK_GATE must name the pinned absolute executable");',
  'const reported = JSON.parse(execFileSync(process.env.RK_GATE, ["paths", "--json"], { encoding: "utf8", windowsHide: true }));',
  'const paths = select(reported);',
  'fs.writeFileSync(path.join(process.env.RUNNER_TEMP, "gate-cache-paths.json"), JSON.stringify(paths, null, 2) + "\\n");',
  'fs.appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(paths).map(([key, value]) => `${key}=${value}\\n`).join(""));',
].join("\n");

function gateCachePathStep(condition = null) {
  return [
    "      - name: Read reusable cache paths from the pinned gate",
    "        id: gate-paths",
    ...(condition ? [`        if: ${condition}`] : []),
    "        shell: bash",
    "        run: |",
    "          node --input-type=commonjs <<'GATE_PATHS'",
    ...GATE_CACHE_PATHS_SCRIPT.split("\n").map((line) => "          " + line),
    "          GATE_PATHS",
  ];
}

// Use the exact same selected paths for restore and save. Known Cargo lock
// sentinels inside the compiler/output trees are transient, unlike Cargo.lock.
const GATE_HOME_CACHE_PATHS = Object.freeze([
  ...["cache_dir", "artifacts_dir", "builds_dir", "build_dir", "local_identities_file", "unit_use_dir"].map((key) => `            \${{ steps.gate-paths.outputs.${key} }}`),
  ...["build_dir", "builds_dir"].flatMap((key) => [".cargo-lock", ".cargo-build-lock"].map((name) => `            !\${{ steps.gate-paths.outputs.${key} }}/**/${name}`)),
  "            ~/.cargo/registry/index/",
  "            ~/.cargo/registry/cache/",
  "            ~/.cargo/git/db/",
]);

export function gateCacheChanged(paths, marker, fsApi = fs, pathApi = path) {
  if (!fsApi.existsSync(marker)) return false;
  const restored = fsApi.statSync(marker).mtimeMs;
  const ignored = new Set([".gate-last-built.json", ".rustc_info.json", ".cargo-lock", ".cargo-build-lock"]);
  const changedUnder = (dir) => {
    if (!fsApi.existsSync(dir) || !fsApi.lstatSync(dir).isDirectory()) return false;
    for (const entry of fsApi.readdirSync(dir, { withFileTypes: true })) {
      const file = pathApi.join(dir, entry.name);
      if (entry.isDirectory() ? changedUnder(file) : entry.isFile() && !ignored.has(entry.name) && fsApi.statSync(file).mtimeMs > restored) return true;
    }
    return false;
  };
  if (changedUnder(paths.build_dir)) return true;
  if (!fsApi.existsSync(paths.builds_dir)) return false;
  // Source copies and their indexes do not mean that any product was compiled.
  return fsApi.readdirSync(paths.builds_dir, { withFileTypes: true }).some((entry) => entry.isDirectory() && changedUnder(pathApi.join(paths.builds_dir, entry.name, "out")));
}

export const GATE_CACHE_CHANGED_SCRIPT = [
  'const fs = require("node:fs");',
  'const path = require("node:path");',
  `const compiled = (${gateCacheChanged.toString()});`,
  'const paths = JSON.parse(fs.readFileSync(path.join(process.env.RUNNER_TEMP, "gate-cache-paths.json"), "utf8"));',
  'const changed = compiled(paths, path.join(process.env.RUNNER_TEMP, "gate-home-restored"));',
  'fs.appendFileSync(process.env.GITHUB_OUTPUT, `changed=${changed}\\n`);',
  'console.log(`Gate cache: compiled since restore: ${changed}; unchanged compiler data is not saved again`);',
].join("\n");
const GATE_HOME_CACHE_PIN = "55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0";
// The rust-hybrid ci job's limit: 60 less the guard (2), the check job (15) and the prune job (5). job-limits.test.mjs
// holds the sum.
export const CI_JOB_LIMIT_MINUTES = 38;
// What the rest of the chain may take around the ci job: guard 2 + check 15 + prune 5. The jobs run one after another
// (guard, check, ci, prune), so a run's longest is the ci job's limit plus this. ci-seed.test.mjs reads the three
// rendered limits and holds the sum.
export const CI_OTHER_JOBS_MINUTES = 22;
/** The longest a seeding run can take with this ciSeed.timeoutMinutes: the number Adrian's approval must cover (G16). */
export const ciSeedRunMinutes = (timeoutMinutes) => timeoutMinutes + CI_OTHER_JOBS_MINUTES;
export const CI_SEED_MAX_DAYS = 7;
const CI_SEED_KEYS = ["timeoutMinutes", "approvedBy", "quote", "issue", "expires"];
const CI_SEED_ISSUE_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,60}\/[A-Za-z0-9][A-Za-z0-9._-]{0,99}#[1-9][0-9]{0,9}$/;
const utcDay = (date) => date.toISOString().slice(0, 10);

/**
 * ciSeed (rust-hybrid ci only; orthic#36 item 142): the recorded approval of ONE seeding run longer than the ci job's
 * limit. A cold build that passes the limit is stopped and saves nothing, so every later run is cold too; the one way
 * out is a run with a higher limit, and a run over 60 minutes is Adrian's alone to approve (OWNER-DECISIONS G16). The
 * entry is that approval written down: who, his words, where they stand, the ci job's limit and the last day.
 * `timeoutMinutes` is the ci job's limit, not the run's: he approves a whole run, and the run is that limit plus the
 * other jobs of the chain (ciSeedRunMinutes), so the entry carries his number less CI_OTHER_JOBS_MINUTES at most.
 * `approvedBy` is a string anyone can type, so the entry is valid only where his words exist at `issue`; the reviewer
 * checks the quote against that source before the commit lands. The code holds the rest: the shape, the last day (at
 * most 7 days ahead, refused once past), and that the raised limit reaches one run only (ciJobTimeoutMinutes).
 */
function validateCiSeed(manifest, errors, now) {
  const seed = manifest.ciSeed;
  if (seed === undefined) return;
  const g16 = "a run over 60 minutes needs Adrian's own words (OWNER-DECISIONS G16)";
  if (seed === null || typeof seed !== "object" || Array.isArray(seed)) {
    errors.push(`ciSeed must be an object { ${CI_SEED_KEYS.join(", ")} }; ${g16}`);
    return;
  }
  if (manifest.profile !== "rust-hybrid") errors.push("ciSeed is only valid for profile 'rust-hybrid'");
  for (const key of Object.keys(seed)) if (!CI_SEED_KEYS.includes(key)) errors.push(`ciSeed has an unknown field: ${key}`);
  if (!Number.isInteger(seed.timeoutMinutes) || seed.timeoutMinutes <= CI_JOB_LIMIT_MINUTES || seed.timeoutMinutes > 360) {
    errors.push(`ciSeed.timeoutMinutes must be a whole number above ${CI_JOB_LIMIT_MINUTES} (the ci job's own limit) and at most 360: the ci job's limit for this one run. The run Adrian approves is the whole chain, this limit plus ${CI_OTHER_JOBS_MINUTES} minutes (guard 2 + check 15 + prune 5), so it is his number less ${CI_OTHER_JOBS_MINUTES} at most`);
  }
  if (seed.approvedBy !== "Adrian") errors.push(`ciSeed.approvedBy must be "Adrian": ${g16}`);
  if (typeof seed.quote !== "string" || seed.quote.trim().length < 2 || seed.quote.length > 500 || /[\r\n]/.test(seed.quote)) {
    errors.push(`ciSeed.quote must be Adrian's own words approving this run, on one line (at most 500 characters): ${g16}`);
  }
  if (typeof seed.issue !== "string" || !CI_SEED_ISSUE_RE.test(seed.issue)) {
    errors.push("ciSeed.issue must name where Adrian's words stand, as <owner>/<repository>#<number>; the reviewer checks the quote there before the entry lands");
  }
  const day = typeof seed.expires === "string" && /^[0-9]{4}-[0-9]{2}-[0-9]{2}$/.test(seed.expires) ? new Date(`${seed.expires}T00:00:00Z`) : null;
  if (!day || Number.isNaN(day.getTime()) || utcDay(day) !== seed.expires) {
    errors.push("ciSeed.expires must be a real date, YYYY-MM-DD (UTC): the last day the seeding run may start");
    return;
  }
  const today = utcDay(now);
  const last = utcDay(new Date(Date.parse(`${today}T00:00:00Z`) + CI_SEED_MAX_DAYS * 86400000));
  if (seed.expires < today) errors.push(`ciSeed expired on ${seed.expires} (today is ${today}, UTC): remove the entry; a new seeding run needs Adrian's own words again (OWNER-DECISIONS G16)`);
  else if (seed.expires > last) errors.push(`ciSeed.expires ${seed.expires} is more than ${CI_SEED_MAX_DAYS} days ahead (today is ${today}, UTC; the last day allowed is ${last}): an approval covers one run soon, not a standing higher limit (OWNER-DECISIONS G16)`);
}

const CI_SEED_INPUT = "github.event_name == 'workflow_dispatch' && inputs.seed_rust_cache";
/**
 * The ci job's `timeout-minutes`. Without ciSeed it is the plain limit. With it, the approved minutes reach exactly one
 * run: a dispatch with seed_rust_cache, on its first attempt (a re-run reuses the inputs, and would be a second run over
 * 60), of the default branch's own tip (the only run that saves the home, GATE_HOME_SAVES). Every other run keeps 38.
 */
function ciJobTimeoutMinutes(manifest) {
  if (!manifest.ciSeed) return String(CI_JOB_LIMIT_MINUTES);
  return `\${{ (${CI_SEED_INPUT} && github.run_attempt == 1 && ${GATE_HOME_SAVES}) && ${manifest.ciSeed.timeoutMinutes} || ${CI_JOB_LIMIT_MINUTES} }}`;
}
/**
 * ciSeed: the first step of the ci job. The manifest check refuses an entry past its last day, but only when someone
 * runs sync or drift; the rendered limit would stay live in the workflow. So the seeding run itself stops, before the
 * checkout and long before a compile, once today (UTC) is past the rendered day. "" without ciSeed; ends with a newline.
 */
function ciSeedExpiryStep(manifest) {
  if (!manifest.ciSeed) return "";
  return [
    "      - name: Stop a seeding run after the approval's last day (G16)",
    `        if: \${{ ${CI_SEED_INPUT} }}`,
    "        shell: bash",
    "        env:",
    `          EXPIRES: "${manifest.ciSeed.expires}"`,
    "          ATTEMPT: \${{ github.run_attempt }}",
    `          TIP: \${{ ${GATE_HOME_SAVES} }}`,
    `          MINUTES: "${manifest.ciSeed.timeoutMinutes}"`,
    `          RUN_MINUTES: "${ciSeedRunMinutes(manifest.ciSeed.timeoutMinutes)}"`,
    "        run: |",
    "          set -euo pipefail",
    "          today=\"$(date -u +%F)\"",
    "          if [[ \"$today\" > \"$EXPIRES\" ]]; then",
    "            echo \"::error::RK_SEED_EXPIRED (G16): the seeding approval in .rightgit.json (ciSeed) ended on $EXPIRES and today is $today (UTC). Nothing was compiled. Remove the entry; a new seeding run needs Adrian's own words.\"",
    "            exit 1",
    "          fi",
    `          if [ "$ATTEMPT" = "1" ] && [ "$TIP" = "true" ]; then echo "Seeding run: this job's limit is $MINUTES minutes on this attempt (ciSeed, last day $EXPIRES). With the guard, check and prune jobs the run may take $RUN_MINUTES minutes: Adrian's approval must cover that number."; else echo "::warning::RK_SEED_NOT_RAISED: the approval covers the first attempt of one dispatch of the default branch's own tip. This is attempt $ATTEMPT (tip: $TIP), so the limit stays ${CI_JOB_LIMIT_MINUTES} minutes."; fi`,
    "",
  ].join("\n");
}
// Only a dispatch on the default branch ref that builds that ref's own tip saves (a gate dispatch of an older commit would
// otherwise leave the newest entry behind the tip); a seeding dispatch on any other ref builds cold and saves nothing.
const GATE_HOME_SAVES = "github.ref_name == github.event.repository.default_branch && inputs.expected_sha == github.sha";
/** `<prefix>-gate-<OS>-<gate commit>`: every entry of one OS built by one gate. A gate that moved reads no older home. */
const gateHomeCachePrefix = (artifactPrefix) => `${artifactPrefix}-gate-\${{ runner.os }}-${RUSTRIGHT_GATE.commit}`;
function gateHomeCacheKeys(artifactPrefix) {
  const toolchain = `${gateHomeCachePrefix(artifactPrefix)}-\${{ steps.rust-toolchain-id.outputs.id }}`;
  return { toolchain, key: `${toolchain}-\${{ github.run_id }}-\${{ github.run_attempt }}` };
}
function ciGateHomeRestore(manifest, artifactPrefix, rustWorkspaces) {
  const keys = gateHomeCacheKeys(artifactPrefix);
  const seeded = manifest.ciIncremental === true;
  return [
    // Build only the gate bootstrap before cache discovery. The engine owns
    // account-wide paths; admission still precedes all application compilation.
    ...gateOnRunnerSteps(CHECK_ACTION_PINS.sha.checkout),
    ...gateCachePathStep(),
    "      - name: Name the Rust toolchain for the gate home's cache key",
    "        id: rust-toolchain-id",
    "        shell: bash",
    // Each workspace's own rustc: a workspace's rust-toolchain.toml (Legion's engine/) applies only inside it (orthic#36, A25).
    "        env:",
    `          WORKSPACES: ${rustWorkspaces.join(" ")}`,
    "        run: |",
    "          set -euo pipefail",
    "          # shellcheck disable=SC2086",
    "          versions=\"$(for w in $WORKSPACES; do [ -d \"$w\" ] || continue; (cd \"$w\" && rustc -Vv); done)\"",
    // No declared workspace folder in this checkout: the id still names a toolchain, the checkout root's.
    "          if [ -z \"$versions\" ]; then versions=\"$(rustc -Vv)\"; fi",
    "          id=\"$(printf '%s\\n' \"$versions\" | sha256sum | cut -c1-16)\"",
    "          echo \"id=$id\" >> \"$GITHUB_OUTPUT\"",
    // Not behind the Rust change detection: the gate decides what runs from its home, and an empty home runs everything.
    "      - name: Restore the gate's home of the newest default-branch run",
    "        id: gate-home",
    `        uses: actions/cache/restore@${GATE_HOME_CACHE_PIN}`,
    "        with:",
    "          path: |",
    ...GATE_HOME_CACHE_PATHS,
    `          key: ${keys.key}`,
    "          restore-keys: |",
    `            ${keys.toolchain}-`,
    // D15: "if cash misses, it should stop, and I need to know why".
    `      - name: ${seeded ? "Stop on a gate home cache miss (D15)" : "Say whether the gate's home was restored"}`,
    "        shell: bash",
    "        env:",
    "          MATCHED: \${{ steps.gate-home.outputs.cache-matched-key }}",
    // Cold admission is explicit (reviewer, 7580608696): only a dispatch with seed_rust_cache, which the owner approves
    // for that run, builds cold, on any ref; so a toolchain change is admitted by dispatching its own branch. There is
    // no label or push route. Only the default branch saves (GATE_HOME_SAVES), so a branch's seeding run seeds nothing.
    ...(seeded ? ["          SEED: \${{ github.event_name == 'workflow_dispatch' && inputs.seed_rust_cache }}"] : []),
    `          PREFIX: ${keys.toolchain}-`,
    "        run: |",
    "          set -euo pipefail",
    "          touch \"$RUNNER_TEMP/gate-home-restored\"",
    "          if [ -n \"$MATCHED\" ]; then echo \"The gate's home was restored from $MATCHED\"; exit 0; fi",
    "          why=\"no entry under $PREFIX: never seeded, evicted after 7 days unused, or the toolchain or the gate changed\"",
    ...(seeded
      ? [
        "          if [ \"$SEED\" = \"true\" ]; then echo \"::warning::RK_CACHE_SEED: $why; building cold to seed it, as this dispatch was approved to.\"; exit 0; fi",
        "          echo \"::error::RK_CACHE_MISS (D15): $why. Application compilation has not started. Bring this to the owner; only a seeding run the owner approved (this workflow dispatched on this ref with seed_rust_cache=true) builds cold, and only on the default branch does it save.\"",
        "          exit 1",
      ]
      : ["          echo \"::warning::RK_CACHE_COLD: $why; the gate builds everything this run.\""]),
    "",
  ].join("\n");
}
function ciGateHomeSave(artifactPrefix) {
  const keys = gateHomeCacheKeys(artifactPrefix);
  return [
    "",
    // success(): a failed or stopped job saves nothing, so a half-built home is never the newest entry (item 137).
    "      - name: Did the gate compile anything this run",
    "        id: gate-home-changed",
    `        if: \${{ success() && ${GATE_HOME_SAVES} }}`,
    "        shell: bash",
    "        run: |",
    "          node --input-type=commonjs <<'GATE_CHANGED'",
    ...GATE_CACHE_CHANGED_SCRIPT.split("\n").map((line) => "          " + line),
    "          GATE_CHANGED",
    "      - name: Save the gate's home for the next run",
    "        id: gate-home-save",
    "        if: \${{ success() && steps.gate-home-changed.outputs.changed == 'true' }}",
    `        uses: actions/cache/save@${GATE_HOME_CACHE_PIN}`,
    "        with:",
    "          path: |",
    ...GATE_HOME_CACHE_PATHS,
    `          key: ${keys.key}`,
  ].join("\n");
}
/**
 * A job that only reads the gate's home (the regenerate lane's re-check): the newest entry of its OS and gate commit,
 * whatever the toolchain, and no save. Ends with a newline.
 */
function gateHomeRestoreOnly(artifactPrefix) {
  const prefix = gateHomeCachePrefix(artifactPrefix);
  return [
    ...gateCachePathStep("steps.changes.outputs.changed == 'true'"),
    "      - name: Restore the gate's home of the newest default-branch run (never saved here)",
    "        if: steps.changes.outputs.changed == 'true'",
    `        uses: actions/cache/restore@${GATE_HOME_CACHE_PIN}`,
    "        with:",
    "          path: |",
    ...GATE_HOME_CACHE_PATHS,
    `          key: ${prefix}-regenerate-\${{ github.run_id }}-\${{ github.run_attempt }}`,
    "          restore-keys: |",
    `            ${prefix}-`,
    "",
  ].join("\n");
}

/**
 * The prune runs in its own job (orthic#36 7573345560), so the ci job, which runs the dispatched commit's code and the
 * repository's build scripts, keeps `contents: read`. This job checks nothing out and runs no repository code; it holds
 * `actions: write` only to delete cache entries, and only on a dispatch of the default branch's own tip, and only after every ci leg succeeded (proposal 25).
 * It keeps the newest entry of each OS, gate commit and toolchain and deletes the rest; an older toolchain's or gate's
 * entry stays until GitHub evicts it after 7 days unused.
 */
function ciGateHomePruneJob(artifactPrefix) {
  return [
    "  gate-home-prune:",
    "    needs: [ci]",
    `    if: \${{ needs.ci.result == 'success' && ${GATE_HOME_SAVES} }}`,
    "    runs-on: ubuntu-24.04",
    "    timeout-minutes: 5",
    "    permissions:",
    "      actions: write",
    "    steps:",
    "      - name: Keep only the newest gate home of each OS, gate commit and toolchain",
    "        shell: bash",
    "        env:",
    "          GH_TOKEN: \${{ github.token }}",
    `          PREFIX: ${artifactPrefix}-gate-`,
    "        run: |",
    "          set -euo pipefail",
    "          seen=\" \"",
    "          while read -r key; do",
    "            group=\"$(printf '%s\\n' \"$\{key#\"$PREFIX\"}\" | cut -d- -f1-3)\"",
    "            case \"$seen\" in",
    "              *\" $group \"*) gh cache delete \"$key\" --repo \"$GITHUB_REPOSITORY\"; echo \"deleted $key\" ;;",
    "              *) seen=\"$seen$group \"; echo \"kept $key\" ;;",
    "            esac",
    "          done < <(gh cache list --repo \"$GITHUB_REPOSITORY\" --ref \"$GITHUB_REF\" --key \"$PREFIX\" --sort created_at --order desc --limit 100 --json key --jq '.[].key')",
  ].join("\n");
}

/** ciIncremental: Xcode DerivedData cache step (leading newline; "" when unset). */
function derivedDataStep(manifest) {
  if (manifest.ciIncremental !== true) return "";
  return [
    "",
    "      - name: Cache Xcode DerivedData",
    "        if: ${{ runner.os == 'macOS' }}",
    `        uses: ${CACHE_ACTION_PIN}`,
    "        with:",
    "          path: ~/Library/Developer/Xcode/DerivedData",
    "          key: ${{ runner.os }}-${{ matrix.os }}-deriveddata-${{ hashFiles('**/Cargo.lock', '**/Package.resolved', '**/*.xcodeproj/project.pbxproj') }}",
    "          restore-keys: |",
    "            ${{ runner.os }}-${{ matrix.os }}-deriveddata-",
  ].join("\n");
}

// sign-existing lane job (Orthic-Labs/rightkit#257). Signs an already-qualified artifact of ANOTHER run; it never builds,
// never passes --release, never notarizes. Run id, artifact and source sha arrive as workflow_dispatch inputs and reach the
// shell only through env vars, after a format check. The keychain install and removal steps use the Apple signing secrets
// and a temporary keychain. Bash here avoids a braced upper-case variable, which the
// template engine would read as a placeholder.
function signExistingJob(manifest) {
  const sign = manifest.signExisting;
  const runner = manifest.matrix.os.find((os) => MACOS_RUNNER_RE.test(os));
  const pm = parsePackageManager(manifest.packageManager);
  const exec = { pnpm: "pnpm exec", npm: "npm exec --", yarn: "yarn exec" }[pm.name];
  const environment = sign.environment ?? releaseEnvironment(manifest, "signing");
  return `
  sign-existing:
    # Default branch only: the signing code and sign manifest come from this revision, and the protected
    # environment's rules (required reviewers, branch policy) apply. Nothing here compiles the app.
    needs: [private-repo-guard]
    if: \${{ github.event_name == 'workflow_dispatch' && github.ref_name == github.event.repository.default_branch }}
    environment: ${environment}
    runs-on: ${runner}
    timeout-minutes: 30
    permissions:
      contents: read
      actions: read
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: \${{ github.sha }}
          fetch-depth: 0
          persist-credentials: false
      - uses: actions/setup-node@820762786026740c76f36085b0efc47a31fe5020 # v7.0.0
        with:
          node-version: ${String(manifest.matrix.node[0])}
          package-manager-cache: false
${pm.setup ? `${pm.setup}\n` : ""}      - run: ${pm.installCommand}${ownershipStep(manifest, "sign-existing")}
      - name: Verify the existing artifact belongs to this repository, run and source commit
        id: verify
        shell: bash
        env:
          GH_TOKEN: \${{ github.token }}
          INPUT_RUN_ID: \${{ inputs.run_id }}
          INPUT_ARTIFACT: \${{ inputs.artifact }}
          INPUT_SOURCE_SHA: \${{ inputs.source_sha }}
        run: |
          set -euo pipefail
          fail() { echo "sign-existing refused: $*" >&2; exit 1; }
          command -v jq >/dev/null || fail "jq is not available on this runner"
          [[ "$INPUT_RUN_ID" =~ ^[1-9][0-9]{0,19}$ ]] || fail "run_id must be a numeric workflow run id"
          [[ "$INPUT_ARTIFACT" =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$ ]] || fail "artifact must be a numeric artifact id or a plain artifact name"
          [[ "$INPUT_SOURCE_SHA" =~ ^[0-9a-f]{7,40}$ ]] || fail "source_sha must be 7 to 40 lowercase hexadecimal characters"
          run_json="$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$INPUT_RUN_ID")"
          run_id="$(jq -r '.id' <<<"$run_json")"
          run_repo="$(jq -r '.repository.full_name' <<<"$run_json")"
          run_repo_id="$(jq -r '.repository.id' <<<"$run_json")"
          head_repo="$(jq -r '.head_repository.full_name // empty' <<<"$run_json")"
          head_repo_id="$(jq -r '.head_repository.id // empty' <<<"$run_json")"
          head_sha="$(jq -r '.head_sha' <<<"$run_json")"
          status="$(jq -r '.status' <<<"$run_json")"
          conclusion="$(jq -r '.conclusion // empty' <<<"$run_json")"
          [ "$run_id" = "$INPUT_RUN_ID" ] || fail "run id mismatch"
          [ "$run_repo" = "$GITHUB_REPOSITORY" ] || fail "run $INPUT_RUN_ID belongs to $run_repo, not $GITHUB_REPOSITORY"
          [ "$head_repo" = "$GITHUB_REPOSITORY" ] && [ "$head_repo_id" = "$run_repo_id" ] || fail "run $INPUT_RUN_ID was built from another repository or a fork"
          [ "$status" = completed ] && [ "$conclusion" = success ] || fail "run $INPUT_RUN_ID is $status/$conclusion, not a successful completed run"
          [[ "$head_sha" =~ ^[0-9a-f]{40}$ ]] || fail "run head sha is not a full commit sha"
          case "$head_sha" in "$INPUT_SOURCE_SHA"*) ;; *) fail "run $INPUT_RUN_ID head sha $head_sha does not start with source_sha $INPUT_SOURCE_SHA" ;; esac
          artifacts_json="$(gh api --paginate "repos/$GITHUB_REPOSITORY/actions/runs/$INPUT_RUN_ID/artifacts?per_page=100" | jq -s '[.[].artifacts[]]')"
          if [[ "$INPUT_ARTIFACT" =~ ^[0-9]+$ ]]; then
            picked="$(jq -c --argjson id "$INPUT_ARTIFACT" '[.[] | select(.id == $id)]' <<<"$artifacts_json")"
          else
            picked="$(jq -c --arg name "$INPUT_ARTIFACT" '[.[] | select(.name == $name)]' <<<"$artifacts_json")"
          fi
          [ "$(jq 'length' <<<"$picked")" = 1 ] || fail "artifact $INPUT_ARTIFACT is not exactly one artifact of run $INPUT_RUN_ID"
          artifact_id="$(jq -r '.[0].id' <<<"$picked")"
          artifact_name="$(jq -r '.[0].name' <<<"$picked")"
          [ "$(jq -r '.[0].expired' <<<"$picked")" = false ] || fail "artifact $artifact_name has expired"
          [ "$(jq -r '.[0].workflow_run.id' <<<"$picked")" = "$INPUT_RUN_ID" ] || fail "artifact $artifact_name belongs to another run"
          [ "$(jq -r '.[0].workflow_run.head_sha' <<<"$picked")" = "$head_sha" ] || fail "artifact $artifact_name was built from another commit"
          [ "$(jq -r '.[0].workflow_run.head_repository_id' <<<"$picked")" = "$run_repo_id" ] || fail "artifact $artifact_name was built from another repository"
          [[ "$artifact_name" =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$ ]] || fail "artifact name is not a plain name"
          git cat-file -e "$head_sha^{commit}" 2>/dev/null || fail "source commit $head_sha is not in this repository's history"
          git merge-base --is-ancestor "$head_sha" "$GITHUB_SHA" || fail "source commit $head_sha is not an ancestor of the signing revision $GITHUB_SHA"
          mkdir -p "$RUNNER_TEMP/existing-signed"
          jq -n --arg r "$GITHUB_REPOSITORY" --arg n "$run_id" --argjson a "$artifact_id" --arg m "$artifact_name" --arg s "$head_sha" --arg q "$INPUT_SOURCE_SHA" --arg g "$GITHUB_SHA" '{schema: 1, repository: $r, runId: $n, artifactId: $a, artifactName: $m, sourceSha: $s, requestedSourceSha: $q, signingRevision: $g}' > "$RUNNER_TEMP/existing-signed/source-verification.json"
          {
            printf 'run_id=%s\\n' "$run_id"
            printf 'artifact_id=%s\\n' "$artifact_id"
            printf 'artifact_name=%s\\n' "$artifact_name"
            printf 'head_sha=%s\\n' "$head_sha"
          } >> "$GITHUB_OUTPUT"
      - name: Download the verified artifact
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: \${{ steps.verify.outputs.artifact_name }}
          run-id: \${{ steps.verify.outputs.run_id }}
          repository: \${{ github.repository }}
          github-token: \${{ github.token }}
          path: \${{ runner.temp }}/existing-artifact
      - name: Install Apple signing identity in temporary keychain
        shell: bash
        env:
          APPLE_CERTIFICATE_BASE64: \${{ secrets.APPLE_CERTIFICATE_BASE64 }}
          APPLE_CERTIFICATE_PASSWORD: \${{ secrets.APPLE_CERTIFICATE_PASSWORD }}
          APPLE_KEYCHAIN_PASSWORD: \${{ secrets.APPLE_KEYCHAIN_PASSWORD }}
        run: |
          set -euo pipefail
          certificate_path="$RUNNER_TEMP/apple-signing.p12"
          keychain_path="$RUNNER_TEMP/apple-signing.keychain-db"
          printf '%s' "$APPLE_CERTIFICATE_BASE64" | base64 --decode > "$certificate_path"
          security create-keychain -p "$APPLE_KEYCHAIN_PASSWORD" "$keychain_path"
          security set-keychain-settings -lut 21600 "$keychain_path"
          security unlock-keychain -p "$APPLE_KEYCHAIN_PASSWORD" "$keychain_path"
          security import "$certificate_path" -P "$APPLE_CERTIFICATE_PASSWORD" -A -t cert -f pkcs12 -k "$keychain_path"
          security set-key-partition-list -S apple-tool:,apple: -k "$APPLE_KEYCHAIN_PASSWORD" "$keychain_path"
          security list-keychain -d user -s "$keychain_path"
      - name: Developer ID sign existing artifact (no rebuild, no notarization)
        shell: bash
        env:
          APPLE_DEVELOPER_ID: \${{ vars.APPLE_DEVELOPER_ID }}
        run: |
          set -euo pipefail
          downloaded="$RUNNER_TEMP/existing-artifact"
          work="$RUNNER_TEMP/existing-sign"
          rm -rf "$work" && mkdir -p "$work" "$RUNNER_TEMP/existing-signed"
          zips=()
          while IFS= read -r -d '' file; do zips+=("$file"); done < <(find "$downloaded" -type f -name '*.zip' -print0)
          if [ "\${#zips[@]}" -eq 1 ]; then
            ditto -x -k "\${zips[0]}" "$work"
            out="$(basename "\${zips[0]}")"
          elif [ "\${#zips[@]}" -eq 0 ]; then
            ditto "$downloaded" "$work"
            out="signed-artifact.zip"
          else
            echo "sign-existing refused: the artifact holds more than one zip" >&2
            exit 1
          fi
          ${exec} right-release sign-mac-files --artifact "$work" --manifest "$GITHUB_WORKSPACE/${sign.macSignManifest}" --metadata "$work/${sign.macPayloadMetadata}" --evidence "$RUNNER_TEMP/existing-signed/sign-evidence.json"
          ditto -c -k "$work" "$RUNNER_TEMP/existing-signed/$out"
      - name: Upload signed existing artifact
        uses: ${UPLOAD_ARTIFACT_PIN}
        with:
          name: signed-\${{ steps.verify.outputs.artifact_name }}-\${{ steps.verify.outputs.head_sha }}
          path: |
            \${{ runner.temp }}/existing-signed/*.zip
            \${{ runner.temp }}/existing-signed/sign-evidence.json
            \${{ runner.temp }}/existing-signed/source-verification.json
          retention-days: ${SIGN_EXISTING_RETENTION_DAYS}
          if-no-files-found: error
      - name: Remove Apple signing material
        if: \${{ always() }}
        shell: bash
        run: |
          security delete-keychain "$RUNNER_TEMP/apple-signing.keychain-db" 2>/dev/null || true
          rm -f "$RUNNER_TEMP/apple-signing.p12"
`;
}

function windowsSigningJob(manifest, pm, artifactPrefix) {
  if (manifest.candidate?.signWindows !== true) return "";
  const nodeVersion = String(manifest.matrix.node[0]);
  const releaseChain = manifest.candidate.releaseChain;
  const finalizeCommand = releaseChain
    ? `${pm.runPrefix} ${releaseChain.windowsFinalizeScript}`
    : "pnpm exec right-release build --platform win --skip-checks";
  const finalizeEnvironment = releaseChain
    ? `          RIGHT_GIT_UNSIGNED_CANDIDATE_ROOT: \${{ runner.temp }}/unsigned-windows-candidate
          RIGHT_GIT_FINALIZED_WINDOWS_ROOT: \${{ runner.temp }}/finalized-windows
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}`
    : `          LEGION_UNSIGNED_CANDIDATE_ROOT: \${{ runner.temp }}/unsigned-windows-candidate
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
          LEGION_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}`;
  // Orthic-Labs/rightkit#183: a source QA receipt carried in the candidate handoff (`qa/source.receipt.json`, written by
  // `right-release qa --stage source --carry-to <artifact root>/qa`) is read by `right-release build`. Absent file: no effect.
  const qaReceiptEnvironment = `\n          RIGHT_RELEASE_QA_RECEIPT: \${{ runner.temp }}/unsigned-windows-candidate/qa`;
  const uploadPath = releaseChain
    ? "            ${{ runner.temp }}/finalized-windows/**"
    : "            dist/releases/windows/**\n            .right-release/receipts/windows-*.json";
  return `
  windows-sign:
    needs: [admission, candidate]
    if: \${{ needs.admission.outputs.signed_qualification == 'true' }}
    environment: ${releaseEnvironment(manifest, "signing")}
    strategy:
      fail-fast: false
      matrix:
${signingMatrix(manifest, "windows")}
    runs-on: \${{ matrix.os }}
    permissions:
      contents: read
      id-token: write
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: \${{ needs.admission.outputs.source_revision }}
          fetch-depth: 0
          persist-credentials: false
      - uses: actions/setup-node@820762786026740c76f36085b0efc47a31fe5020 # v7.0.0
        with:
          node-version: ${nodeVersion}
          package-manager-cache: false
${pm.setup}
      - uses: dtolnay/rust-toolchain@f8be11a05b1d4f3fcebe6410cc16743212b999b0
        with:
          targets: \${{ matrix.targetTriple }}
      - run: ${pm.installCommand}
      - name: Initialize Windows signing stage summary
        run: ${pm.runPrefix} ${manifest.candidate.stageSummaryScript}
        env:
          RIGHT_GIT_STAGE_ACTION: init
          RIGHT_GIT_STAGE_ROOT: \${{ runner.temp }}/right-git-stage-summary
          RIGHT_GIT_STAGE_EVIDENCE_ROOT: \${{ runner.temp }}/finalized-windows
          RIGHT_GIT_STAGE: windows-sign
          RIGHT_GIT_STAGE_PRODUCER: windows-sign-\${{ matrix.architecture }}
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
          RIGHT_GIT_RELEASE_PLATFORM: \${{ matrix.platform }}
          RIGHT_GIT_RELEASE_ARCHITECTURE: \${{ matrix.architecture }}
          RIGHT_GIT_RUN_ID: \${{ github.run_id }}
          RIGHT_GIT_RUN_ATTEMPT: \${{ github.run_attempt }}
      - name: Download exact unsigned Windows candidate
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-candidate-\${{ matrix.platform }}-\${{ matrix.architecture }}-\${{ needs.admission.outputs.version }}-\${{ needs.admission.outputs.source_revision }}\${{ needs.admission.outputs.artifact_suffix }}
          path: \${{ runner.temp }}/unsigned-windows-candidate
      - name: Authenticate to Azure with GitHub OIDC
        uses: azure/login@${AZURE_LOGIN_SHA} # v3
        with:
          client-id: \${{ vars.AZURE_CLIENT_ID }}
          tenant-id: \${{ vars.AZURE_TENANT_ID }}
          subscription-id: \${{ vars.AZURE_SUBSCRIPTION_ID }}
      - name: Install pinned Artifact Signing client
        shell: pwsh
        run: |
          $ErrorActionPreference = 'Stop'
          $tools = Join-Path $env:RUNNER_TEMP 'artifact-signing-tools'
          New-Item -ItemType Directory -Force -Path $tools | Out-Null
          $client = Join-Path $tools 'client.zip'
          $sdk = Join-Path $tools 'sdk.zip'
          Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/microsoft.artifactsigning.client/${ARTIFACT_SIGNING_CLIENT_VERSION}/microsoft.artifactsigning.client.${ARTIFACT_SIGNING_CLIENT_VERSION}.nupkg' -OutFile $client
          Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.buildtools/${WINDOWS_SDK_BUILD_TOOLS_VERSION}/microsoft.windows.sdk.buildtools.${WINDOWS_SDK_BUILD_TOOLS_VERSION}.nupkg' -OutFile $sdk
          if ((Get-FileHash $client -Algorithm SHA256).Hash -ne '${ARTIFACT_SIGNING_CLIENT_SHA256}') { throw 'Artifact Signing client hash mismatch' }
          if ((Get-FileHash $sdk -Algorithm SHA256).Hash -ne '${WINDOWS_SDK_BUILD_TOOLS_SHA256}') { throw 'Windows SDK Build Tools hash mismatch' }
          Expand-Archive $client (Join-Path $tools 'client')
          Expand-Archive $sdk (Join-Path $tools 'sdk')
          "AZURE_ARTIFACT_SIGNING_DLIB_PATH=$tools\\client\\bin\\x64\\Azure.CodeSigning.Dlib.dll" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
          "AZURE_SIGNTOOL_PATH=$tools\\sdk\\bin\\10.0.26100.0\\x64\\signtool.exe" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
      - name: Sign & finalize Windows candidate
        run: ${finalizeCommand}
        env:
${finalizeEnvironment}${qaReceiptEnvironment}
          RIGHT_GIT_RELEASE_PLATFORM: \${{ matrix.platform }}
          RIGHT_GIT_RELEASE_ARCHITECTURE: \${{ matrix.architecture }}
          AZURE_ARTIFACT_SIGNING_ENDPOINT: \${{ vars.AZURE_ARTIFACT_SIGNING_ENDPOINT }}
          AZURE_ARTIFACT_SIGNING_ACCOUNT: \${{ vars.AZURE_ARTIFACT_SIGNING_ACCOUNT }}
          AZURE_ARTIFACT_SIGNING_PROFILE: \${{ vars.AZURE_ARTIFACT_SIGNING_PROFILE }}
      - name: Finalize Windows signing stage summary
        if: \${{ always() }}
        run: ${pm.runPrefix} ${manifest.candidate.stageSummaryScript}
        env:
          RIGHT_GIT_STAGE_ACTION: finalize
          RIGHT_GIT_STAGE_ROOT: \${{ runner.temp }}/right-git-stage-summary
          RIGHT_GIT_STAGE_EVIDENCE_ROOT: \${{ runner.temp }}/finalized-windows
          RIGHT_GIT_STAGE: windows-sign
          RIGHT_GIT_STAGE_PRODUCER: windows-sign-\${{ matrix.architecture }}
          RIGHT_GIT_STAGE_STATUS: \${{ job.status == 'success' && 'SUCCEEDED' || 'FAILED' }}
          RIGHT_GIT_STAGE_EXIT_CODE: \${{ job.status == 'success' && '0' || '1' }}
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
          RIGHT_GIT_RELEASE_PLATFORM: \${{ matrix.platform }}
          RIGHT_GIT_RELEASE_ARCHITECTURE: \${{ matrix.architecture }}
          RIGHT_GIT_RUN_ID: \${{ github.run_id }}
          RIGHT_GIT_RUN_ATTEMPT: \${{ github.run_attempt }}
      - name: Upload signed Windows candidate
        if: \${{ always() }}
        uses: actions/upload-artifact@${UPLOAD_ARTIFACT_SHA} # v4
        with:
          name: ${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-signed-windows-\${{ matrix.architecture }}-\${{ needs.admission.outputs.version }}-\${{ needs.admission.outputs.source_revision }}\${{ needs.admission.outputs.artifact_suffix }}
          path: |
${uploadPath}
          if-no-files-found: error
      - name: Upload Windows signing stage summary
        if: \${{ always() }}
        uses: actions/upload-artifact@${UPLOAD_ARTIFACT_SHA} # v4
        with:
          name: ${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-windows-sign-\${{ matrix.architecture }}-\${{ needs.admission.outputs.version }}-\${{ needs.admission.outputs.source_revision }}\${{ needs.admission.outputs.artifact_suffix }}
          path: \${{ runner.temp }}/right-git-stage-summary/stage-summary.json
          if-no-files-found: error
`.trimEnd();
}

function macosSigningJob(manifest, pm, artifactPrefix) {
  if (manifest.candidate?.signMacos !== true) return "";
  const nodeVersion = String(manifest.matrix.node[0]);
  const releaseChain = manifest.candidate.releaseChain;
  const finalizeCommand = releaseChain
    ? `${pm.runPrefix} ${releaseChain.macosFinalizeScript}`
    : "pnpm exec right-release build --platform mac --skip-checks";
  const finalizeEnvironment = releaseChain
    ? `          RIGHT_GIT_UNSIGNED_CANDIDATE_ROOT: \${{ runner.temp }}/unsigned-macos-candidate
          RIGHT_GIT_FINALIZED_MACOS_ROOT: \${{ runner.temp }}/finalized-macos
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}`
    : `          LEGION_UNSIGNED_CANDIDATE_ROOT: \${{ runner.temp }}/unsigned-macos-candidate
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
          LEGION_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}`;
  const qaReceiptEnvironment = `\n          RIGHT_RELEASE_QA_RECEIPT: \${{ runner.temp }}/unsigned-macos-candidate/qa`;
  const uploadPath = releaseChain
    ? "            ${{ runner.temp }}/finalized-macos/**"
    : "            dist/releases/mac/**\n            .right-release/receipts/macos-*.json";
  return `
  macos-sign:
    needs: [admission, candidate]
    if: \${{ needs.admission.outputs.signed_qualification == 'true' }}
    environment: ${releaseEnvironment(manifest, "signing")}
    strategy:
      fail-fast: false
      matrix:
${signingMatrix(manifest, "macos")}
    runs-on: \${{ matrix.os }}
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: \${{ needs.admission.outputs.source_revision }}
          fetch-depth: 0
          persist-credentials: false
      - uses: actions/setup-node@820762786026740c76f36085b0efc47a31fe5020 # v7.0.0
        with:
          node-version: ${nodeVersion}
          package-manager-cache: false
${pm.setup}
      - uses: dtolnay/rust-toolchain@f8be11a05b1d4f3fcebe6410cc16743212b999b0
        with:
          targets: \${{ matrix.targetTriple }}
      - run: ${pm.installCommand}
      - name: Initialize macOS signing stage summary
        run: ${pm.runPrefix} ${manifest.candidate.stageSummaryScript}
        env:
          RIGHT_GIT_STAGE_ACTION: init
          RIGHT_GIT_STAGE_ROOT: \${{ runner.temp }}/right-git-stage-summary
          RIGHT_GIT_STAGE_EVIDENCE_ROOT: \${{ runner.temp }}/finalized-macos
          RIGHT_GIT_STAGE: macos-sign
          RIGHT_GIT_STAGE_PRODUCER: macos-sign-\${{ matrix.architecture }}
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
          RIGHT_GIT_RELEASE_PLATFORM: \${{ matrix.platform }}
          RIGHT_GIT_RELEASE_ARCHITECTURE: \${{ matrix.architecture }}
          RIGHT_GIT_RUN_ID: \${{ github.run_id }}
          RIGHT_GIT_RUN_ATTEMPT: \${{ github.run_attempt }}
      - name: Download exact unsigned macOS candidate
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-candidate-\${{ matrix.platform }}-\${{ matrix.architecture }}-\${{ needs.admission.outputs.version }}-\${{ needs.admission.outputs.source_revision }}\${{ needs.admission.outputs.artifact_suffix }}
          path: \${{ runner.temp }}/unsigned-macos-candidate
      - name: Install Apple signing identity in temporary keychain
        shell: bash
        env:
          APPLE_CERTIFICATE_BASE64: \${{ secrets.APPLE_CERTIFICATE_BASE64 }}
          APPLE_CERTIFICATE_PASSWORD: \${{ secrets.APPLE_CERTIFICATE_PASSWORD }}
          APPLE_KEYCHAIN_PASSWORD: \${{ secrets.APPLE_KEYCHAIN_PASSWORD }}
          APPLE_API_KEY_BASE64: \${{ secrets.APPLE_API_KEY_BASE64 }}
        run: |
          set -euo pipefail
          certificate_path="$RUNNER_TEMP/apple-signing.p12"
          key_path="$RUNNER_TEMP/AuthKey.p8"
          keychain_path="$RUNNER_TEMP/apple-signing.keychain-db"
          printf '%s' "$APPLE_CERTIFICATE_BASE64" | base64 --decode > "$certificate_path"
          printf '%s' "$APPLE_API_KEY_BASE64" | base64 --decode > "$key_path"
          security create-keychain -p "$APPLE_KEYCHAIN_PASSWORD" "$keychain_path"
          security set-keychain-settings -lut 21600 "$keychain_path"
          security unlock-keychain -p "$APPLE_KEYCHAIN_PASSWORD" "$keychain_path"
          security import "$certificate_path" -P "$APPLE_CERTIFICATE_PASSWORD" -A -t cert -f pkcs12 -k "$keychain_path"
          security set-key-partition-list -S apple-tool:,apple: -k "$APPLE_KEYCHAIN_PASSWORD" "$keychain_path"
          security list-keychain -d user -s "$keychain_path"
          printf 'APPLE_API_KEY_PATH=%s\\n' "$key_path" >> "$GITHUB_ENV"
      - name: Sign, notarize & finalize macOS candidate
        run: ${finalizeCommand}
        env:
${finalizeEnvironment}${qaReceiptEnvironment}
          RIGHT_GIT_RELEASE_PLATFORM: \${{ matrix.platform }}
          RIGHT_GIT_RELEASE_ARCHITECTURE: \${{ matrix.architecture }}
          APPLE_DEVELOPER_ID: \${{ vars.APPLE_DEVELOPER_ID }}
          APPLE_API_KEY: \${{ secrets.APPLE_API_KEY }}
          APPLE_API_ISSUER: \${{ secrets.APPLE_API_ISSUER }}
      - name: Finalize macOS signing stage summary
        if: \${{ always() }}
        run: ${pm.runPrefix} ${manifest.candidate.stageSummaryScript}
        env:
          RIGHT_GIT_STAGE_ACTION: finalize
          RIGHT_GIT_STAGE_ROOT: \${{ runner.temp }}/right-git-stage-summary
          RIGHT_GIT_STAGE_EVIDENCE_ROOT: \${{ runner.temp }}/finalized-macos
          RIGHT_GIT_STAGE: macos-sign
          RIGHT_GIT_STAGE_PRODUCER: macos-sign-\${{ matrix.architecture }}
          RIGHT_GIT_STAGE_STATUS: \${{ job.status == 'success' && 'SUCCEEDED' || 'FAILED' }}
          RIGHT_GIT_STAGE_EXIT_CODE: \${{ job.status == 'success' && '0' || '1' }}
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
          RIGHT_GIT_RELEASE_PLATFORM: \${{ matrix.platform }}
          RIGHT_GIT_RELEASE_ARCHITECTURE: \${{ matrix.architecture }}
          RIGHT_GIT_RUN_ID: \${{ github.run_id }}
          RIGHT_GIT_RUN_ATTEMPT: \${{ github.run_attempt }}
      - name: Upload signed & notarized macOS candidate
        if: \${{ always() }}
        uses: actions/upload-artifact@${UPLOAD_ARTIFACT_SHA} # v4
        with:
          name: ${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-signed-macos-\${{ matrix.architecture }}-\${{ needs.admission.outputs.version }}-\${{ needs.admission.outputs.source_revision }}\${{ needs.admission.outputs.artifact_suffix }}
          path: |
${uploadPath}
          if-no-files-found: error
      - name: Upload macOS signing stage summary
        if: \${{ always() }}
        uses: actions/upload-artifact@${UPLOAD_ARTIFACT_SHA} # v4
        with:
          name: ${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-macos-sign-\${{ matrix.architecture }}-\${{ needs.admission.outputs.version }}-\${{ needs.admission.outputs.source_revision }}\${{ needs.admission.outputs.artifact_suffix }}
          path: \${{ runner.temp }}/right-git-stage-summary/stage-summary.json
          if-no-files-found: error
      - name: Remove Apple signing material
        if: \${{ always() }}
        shell: bash
        run: |
          security delete-keychain "$RUNNER_TEMP/apple-signing.keychain-db" 2>/dev/null || true
          rm -f "$RUNNER_TEMP/apple-signing.p12" "$RUNNER_TEMP/AuthKey.p8"
`.trimEnd();
}

function releaseChainJobs(manifest, pm, artifactPrefix) {
  const chain = manifest.candidate?.releaseChain;
  if (!chain) return "";
  const windowsTarget = candidateTargets(manifest.candidate).find((target) => target.platform === "windows");
  const windowsRunner = windowsTarget.os;
  const windowsArchitecture = windowsTarget.architecture;
  const macosTarget = candidateTargets(manifest.candidate).find((target) => target.platform === "macos");
  const signMacos = manifest.candidate.signMacos === true;
  const macosDependency = signMacos ? ", macos-sign" : "";
  const macosSuccess = signMacos ? " && needs.macos-sign.result == 'success'" : "";
  // Run- and identity-bound: matches exactly what windows-sign/macos-sign
  // uploaded (see windowsSigningJob/macosSigningJob) — no matrix context is
  // available in these non-matrixed jobs, so the platform architecture is a
  // literal derived from the manifest's single windows/macos target.
  const VERSION = "${{ needs.admission.outputs.version }}";
  // Identity-bound artifact names end with the admission artifact_suffix (`-dry-run` on a rehearsal, empty otherwise).
  const SOURCE_REVISION = "${{ needs.admission.outputs.source_revision }}${{ needs.admission.outputs.artifact_suffix }}";
  const windowsSignedArtifact = `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-signed-windows-${windowsArchitecture}-${VERSION}-${SOURCE_REVISION}`;
  const windowsSummaryArtifact = `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-windows-sign-${windowsArchitecture}-${VERSION}-${SOURCE_REVISION}`;
  const macosSignedArtifact = signMacos ? `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-signed-macos-${macosTarget.architecture}-${VERSION}-${SOURCE_REVISION}` : "";
  const macosSummaryArtifact = signMacos ? `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-macos-sign-${macosTarget.architecture}-${VERSION}-${SOURCE_REVISION}` : "";
  // Candidate stage summaries are per (platform, architecture) — see the
  // `Upload candidate stage summary` step in the template. releaseChain
  // requires at most one target per signing platform (validateManifest), so
  // exactly one candidate-windows summary and at most one candidate-macos
  // summary exist for this manifest.
  const candidateWindowsSummaryArtifact = `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-candidate-windows-${windowsArchitecture}-${VERSION}-${SOURCE_REVISION}`;
  const candidateMacosSummaryArtifact = signMacos ? `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-candidate-macos-${macosTarget.architecture}-${VERSION}-${SOURCE_REVISION}` : "";
  const qualificationArtifact = `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-installed-qualification-${VERSION}-${SOURCE_REVISION}`;
  const qualificationSummaryArtifact = `${artifactPrefix}-\${{ github.run_id }}-\${{ github.run_attempt }}-summary-installed-qualification-${VERSION}-${SOURCE_REVISION}`;
  const macosDownload = signMacos
    ? `      - name: Download same-run signed & notarized macOS release
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${macosSignedArtifact}
          path: \${{ runner.temp }}/right-git-release/macos`
    : "";
  const macosSummaryDownload = signMacos
    ? `      - name: Download same-run macOS signing stage summary
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${macosSummaryArtifact}
          path: \${{ runner.temp }}/right-git-release/stage-summaries/macos-sign`
    : "";
  const candidateMacosSummaryDownload = signMacos
    ? `      - name: Download same-run candidate (macOS) stage summary
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${candidateMacosSummaryArtifact}
          path: \${{ runner.temp }}/right-git-release/stage-summaries/candidate-macos`
    : "";
  const finalizedMacosEnv = signMacos ? `\n          RIGHT_GIT_FINALIZED_MACOS_ROOT: \${{ runner.temp }}/right-git-release/macos` : "";
  // Evidence must be bound to this exact run — not merely this
  // version+source_revision — so a stale artifact from a different run
  // cannot satisfy verification. Every job/step from installed-qualification
  // onward carries RIGHT_GIT_RUN_ID/RIGHT_GIT_RUN_ATTEMPT alongside version
  // and source_revision.
  const runIdentityEnv = `          RIGHT_GIT_RUN_ID: \${{ github.run_id }}
          RIGHT_GIT_RUN_ATTEMPT: \${{ github.run_attempt }}`;
  const publishSecretEnvironment = (chain.publishSecrets ?? [])
    .map((name) => `          ${name}: \${{ secrets.${name} }}`)
    .join("\n");
  return `
  installed-qualification:
    needs: [admission, candidate, windows-sign]
    if: \${{ always() && needs.admission.outputs.signed_qualification == 'true' && needs.candidate.result == 'success' }}
    environment: ${releaseEnvironment(manifest, "qualification")}
    runs-on: \${{ vars.${chain.qualificationRunnerVariable} || '${windowsRunner}' }}
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: \${{ needs.admission.outputs.source_revision }}
          fetch-depth: 0
          persist-credentials: false
      - name: Fail closed when protected finalization is absent
        if: \${{ needs.windows-sign.result != 'success' }}
        shell: pwsh
        run: |
          throw 'installed_qualification_failed { reason: prerequisites_absent, detail: "same-run Windows signing/finalization did not succeed" }'
      - name: Download same-run finalized Windows release
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${windowsSignedArtifact}
          path: \${{ runner.temp }}/right-git-release/windows
      - uses: actions/setup-node@820762786026740c76f36085b0efc47a31fe5020 # v7.0.0
        with:
          node-version: ${String(manifest.matrix.node[0])}
          package-manager-cache: false
${pm.setup}
      - run: ${pm.installCommand}
      - name: Initialize installed-qualification stage summary
        run: ${pm.runPrefix} ${manifest.candidate.stageSummaryScript}
        env:
          RIGHT_GIT_STAGE_ACTION: init
          RIGHT_GIT_STAGE_ROOT: \${{ runner.temp }}/right-git-stage-summary
          RIGHT_GIT_STAGE_EVIDENCE_ROOT: \${{ runner.temp }}/right-git-release/qualification
          RIGHT_GIT_STAGE: installed-qualification
          RIGHT_GIT_STAGE_PRODUCER: installed-qualification
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
${runIdentityEnv}
      - name: Run installed-artifact qualification
        run: ${pm.runPrefix} ${chain.installedQualificationScript}
        env:
          GH_TOKEN: \${{ github.token }}
          RIGHT_GIT_FINALIZED_WINDOWS_ROOT: \${{ runner.temp }}/right-git-release/windows
          RIGHT_GIT_QUALIFICATION_EVIDENCE_ROOT: \${{ runner.temp }}/right-git-release/qualification
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
      - name: Finalize installed-qualification stage summary
        if: \${{ always() }}
        run: ${pm.runPrefix} ${manifest.candidate.stageSummaryScript}
        env:
          RIGHT_GIT_STAGE_ACTION: finalize
          RIGHT_GIT_STAGE_ROOT: \${{ runner.temp }}/right-git-stage-summary
          RIGHT_GIT_STAGE_EVIDENCE_ROOT: \${{ runner.temp }}/right-git-release/qualification
          RIGHT_GIT_STAGE: installed-qualification
          RIGHT_GIT_STAGE_PRODUCER: installed-qualification
          RIGHT_GIT_STAGE_STATUS: \${{ job.status == 'success' && 'SUCCEEDED' || 'FAILED' }}
          RIGHT_GIT_STAGE_EXIT_CODE: \${{ job.status == 'success' && '0' || '1' }}
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
${runIdentityEnv}
      - name: Upload installed qualification evidence
        if: \${{ always() }}
        uses: actions/upload-artifact@${UPLOAD_ARTIFACT_SHA} # v4
        with:
          name: ${qualificationArtifact}
          path: \${{ runner.temp }}/right-git-release/qualification/**
          if-no-files-found: error
      - name: Upload installed-qualification stage summary
        if: \${{ always() }}
        uses: actions/upload-artifact@${UPLOAD_ARTIFACT_SHA} # v4
        with:
          name: ${qualificationSummaryArtifact}
          path: \${{ runner.temp }}/right-git-stage-summary/stage-summary.json
          if-no-files-found: error
  publish:
    needs: [admission, installed-qualification${macosDependency}]
    if: \${{ needs.admission.outputs.publish == 'true' && needs.installed-qualification.result == 'success'${macosSuccess} }}
    environment: ${releaseEnvironment(manifest, "publication")}
    runs-on: \${{ vars.${chain.qualificationRunnerVariable} || '${windowsRunner}' }}
    permissions:
      contents: write
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: \${{ needs.admission.outputs.source_revision }}
          fetch-depth: 0
          persist-credentials: false
      - name: Download same-run finalized Windows release
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${windowsSignedArtifact}
          path: \${{ runner.temp }}/right-git-release/windows
${macosDownload}
      - name: Download same-run installed qualification evidence
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${qualificationArtifact}
          path: \${{ runner.temp }}/right-git-release/qualification
      - name: Download same-run candidate (Windows) stage summary
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${candidateWindowsSummaryArtifact}
          path: \${{ runner.temp }}/right-git-release/stage-summaries/candidate-windows
${candidateMacosSummaryDownload}
      - name: Download same-run Windows signing stage summary
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${windowsSummaryArtifact}
          path: \${{ runner.temp }}/right-git-release/stage-summaries/windows-sign
${macosSummaryDownload}
      - name: Download same-run installed-qualification stage summary
        uses: actions/download-artifact@${DOWNLOAD_ARTIFACT_SHA} # v4.3.0
        with:
          name: ${qualificationSummaryArtifact}
          path: \${{ runner.temp }}/right-git-release/stage-summaries/installed-qualification
      - uses: actions/setup-node@820762786026740c76f36085b0efc47a31fe5020 # v7.0.0
        with:
          node-version: ${String(manifest.matrix.node[0])}
          package-manager-cache: false
${pm.setup}
      - run: ${pm.installCommand}
      - name: Verify aggregated release evidence
        run: ${pm.runPrefix} ${chain.evidenceVerificationScript}
        env:
          GH_TOKEN: \${{ github.token }}
          RIGHT_GIT_FINALIZED_WINDOWS_ROOT: \${{ runner.temp }}/right-git-release/windows${finalizedMacosEnv}
          RIGHT_GIT_QUALIFICATION_EVIDENCE_ROOT: \${{ runner.temp }}/right-git-release/qualification
          RIGHT_GIT_STAGE_SUMMARY_ROOT: \${{ runner.temp }}/right-git-release/stage-summaries
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
${runIdentityEnv}
      - name: Publish qualified signed release
        run: ${pm.runPrefix} ${chain.publishScript}
        env:
          GH_TOKEN: \${{ github.token }}
          RIGHT_GIT_FINALIZED_WINDOWS_ROOT: \${{ runner.temp }}/right-git-release/windows${finalizedMacosEnv}
          RIGHT_GIT_QUALIFICATION_EVIDENCE_ROOT: \${{ runner.temp }}/right-git-release/qualification
          RIGHT_GIT_STAGE_SUMMARY_ROOT: \${{ runner.temp }}/right-git-release/stage-summaries
          RIGHT_GIT_RELEASE_VERSION: \${{ needs.admission.outputs.version }}
          RIGHT_GIT_SOURCE_REVISION: \${{ needs.admission.outputs.source_revision }}
${runIdentityEnv}
${publishSecretEnvironment}
`.trimEnd();
}

/**
 * Derive one project name from the target repo's package.json, falling back
 * to the repo directory's basename. Never throws.
 */
export function deriveProjectName(repoPath) {
  try {
    const pkgRaw = fs.readFileSync(path.join(repoPath, "package.json"), "utf8");
    const pkg = JSON.parse(pkgRaw);
    if (typeof pkg.name === "string" && pkg.name.length > 0) {
      return pkg.name.replace(/^@[^/]+\//, "");
    }
  } catch {
    // fall through to directory name
  }
  return path.basename(path.resolve(repoPath));
}

/**
 * Build the flat placeholder -> value map used by render.mjs, from a
 * validated manifest plus the target repo's derived project name.
 */
/** Every managed public workflow runs ownership scanning; repository metadata cannot opt it out. */
export function ownershipStep(manifest, lane = "ci") {
  const { name } = parsePackageManager(manifest.packageManager);
  const command = name === "pnpm" ? "pnpm exec right-release ownership --app ."
    : name === "npm" ? "npm exec -- right-release ownership --app ."
      : "yarn exec right-release ownership --app .";
  // Every lane stays advisory until ownership approval keys are enrolled (Adrian, 2026-10-09);
  // once enrolled, the flag is inert and findings block again.
  const ownershipCommand = `${command} --advisory-when-pending`;
  // A gate-dispatched lane (and a custom or swift-host workflow, lane "workflow-gate") builds inputs.expected_sha, which reaches
  // the script through env. The rust-hybrid release-candidate is dispatch-only and compares against its source_revision. Only
  // release-candidate dispatches declare source_revision: referencing it from other lanes makes actionlint reject their
  // generated workflows. Every other lane keeps github.sha.
  const expectedSha = lane === "workflow-gate" || gateDispatched(manifest, lane);
  const sourceRevision = expectedSha ? null
    : lane !== "release-candidate"
      ? "\${{ github.sha }}"
      : "\${{ inputs.source_revision }}";
  // Ownership approval supports only macOS and Windows (Orthic-Labs/rightkit#245). A rust-hybrid ci
  // job that runs every matrix.os runner (ciAllOs) and declares a Linux runner skips the step there.
  // Manifests with no Linux runner in that matrix render the step unchanged.
  const skipOnLinux = lane === "ci" && manifest.profile === "rust-hybrid" && manifest.ciAllOs === true
    && manifest.matrix.os.some((runner) => /^(ubuntu|linux)/i.test(runner));
  const linuxGuard = skipOnLinux ? "        if: ${{ runner.os != 'Linux' }}\n" : "";
  if (expectedSha) {
    return `\n      - name: RightKit ownership (protected registry roots)\n${linuxGuard}        shell: bash\n        env:\n          RIGHT_GIT_EXPECTED_SHA: \${{ inputs.expected_sha }}\n        run: test "$(git rev-parse HEAD)" = "$RIGHT_GIT_EXPECTED_SHA" && ${ownershipCommand}`;
  }
  return `\n      - name: RightKit ownership (protected registry roots)\n${linuxGuard}        shell: bash\n        run: test "$(git rev-parse HEAD)" = "${sourceRevision}" && ${ownershipCommand}`;
}

/**
 * pnpm stale-lockfile hint for the ci lane. The step runs only when the step
 * before it (the frozen install) failed. It regenerates the lockfile with
 * `pnpm install --lockfile-only` and prints the lockfile's git diff as a patch
 * block. It never changes the job result, which the failed install already
 * decided. Returns "" for npm and yarn, so their renders stay unchanged.
 */
export function lockfilePatchStep(manifest) {
  const { name } = parsePackageManager(manifest.packageManager);
  if (name !== "pnpm") return "";
  return [
    "",
    "      - name: Print pnpm-lock.yaml patch when the lockfile is stale",
    "        if: failure()",
    "        shell: bash",
    "        run: |",
    "          if pnpm install --lockfile-only; then",
    "            if git diff --quiet -- pnpm-lock.yaml; then",
    '              echo "::notice::pnpm-lock.yaml already matches package.json; the frozen install failed for another reason."',
    "            else",
    '              echo "::group::pnpm-lock.yaml patch (apply and commit)"',
    "              git diff -- pnpm-lock.yaml",
    '              echo "::endgroup::"',
    '              echo "::error file=pnpm-lock.yaml::pnpm-lock.yaml is stale; commit the patch above."',
    "            fi",
    "          else",
    '            echo "::error::pnpm install --lockfile-only failed; no lockfile patch was produced."',
    "          fi",
  ].join("\n");
}

// Action pins of the check job follow the template it is rendered into, so one workflow never mixes two pin styles:
// the node-profile lane templates pin by tag, swift-check and the rust-hybrid templates by commit.
const CHECK_SETUP_NODE_SHA_PIN = "actions/setup-node@820762786026740c76f36085b0efc47a31fe5020 # v7.0.0";
const CHECK_ACTION_PINS = Object.freeze({
  tag: Object.freeze({ checkout: "actions/checkout@v5", setupNode: "actions/setup-node@v5" }),
  swift: Object.freeze({ checkout: "actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683 # v4.2.2", setupNode: CHECK_SETUP_NODE_SHA_PIN }),
  sha: Object.freeze({ checkout: "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1", setupNode: CHECK_SETUP_NODE_SHA_PIN }),
});
// Lanes whose jobs compile or test the repository and therefore sit behind the check job (rightkit#833, pipeline invariant P1).
// `publish-npm` is one of them: it checks out the release tag, installs, rebuilds the tarball from source (build-candidate.mjs),
// runs check-release.mjs and only then publishes, so the check runs on the tag's commit before any of that. The others render
// without it: `regenerate` exists to repair what the check flags (derived files, lockfiles), `sign-existing` and `supersede`
// are admitted by @rightkit/release only in their exact rendered shape (`needs: [private-repo-guard]`), and
// `publish-package-managers` builds and tests nothing (it installs, syntax-checks the committed formula and opens a tap pull
// request, or submits a WinGet manifest, for a version that is already released).
// Class A's scan tools, the same pins RightKit's own CI uses: the check is class A in full (cargo-deny, cargo-audit, actionlint),
// and a missing tool fails the check rather than skipping the scan.
const CLASS_A_TOOL_STEPS = Object.freeze([
  "      - name: Install the pinned class A scan tools",
  "        uses: taiki-e/install-action@8cca0918f8471c33515202b73f56ab27f2bed283 # v2.87.29",
  "        with:",
  "          tool: cargo-deny@0.20.2,cargo-audit@0.22.2,shellcheck@0.11.0",
  "      - name: Install the pinned workflow linter",
  "        shell: bash",
  "        env:",
  "          ACTIONLINT_VERSION: \"1.7.12\"",
  "        run: |",
  "          set -euo pipefail",
  "          case \"$RUNNER_OS-$RUNNER_ARCH\" in",
  "            Linux-X64) asset=linux_amd64.tar.gz; sum=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 ;;",
  "            macOS-ARM64) asset=darwin_arm64.tar.gz; sum=aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f ;;",
  "            macOS-X64) asset=darwin_amd64.tar.gz; sum=5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644 ;;",
  "            Windows-X64) asset=windows_amd64.zip; sum=6e7241b51e6817ea6a047693d8e6fed13b31819c9a0dd6c5a726e1592d22f6e9 ;;",
  "            *) echo \"::error::no pinned actionlint for $RUNNER_OS-$RUNNER_ARCH\"; exit 1 ;;",
  "          esac",
  "          archive=\"$RUNNER_TEMP/actionlint-$asset\"",
  "          curl --fail --silent --show-error --location --output \"$archive\" \"https://github.com/rhysd/actionlint/releases/download/v$ACTIONLINT_VERSION/actionlint_\"\"$ACTIONLINT_VERSION\"\"_$asset\"",
  // Hash from stdin: GNU sha256sum escapes a path with backslashes (every Windows $RUNNER_TEMP) and prefixes the line with "\".
  "          actual=\"$( (sha256sum < \"$archive\" 2>/dev/null || shasum -a 256 < \"$archive\") | cut -d' ' -f1)\"",
  "          [ \"$actual\" = \"$sum\" ] || { echo \"::error::actionlint archive checksum mismatch\"; exit 1; }",
  "          mkdir -p \"$RUNNER_TEMP/actionlint-bin\"",
  "          case \"$asset\" in *.zip) unzip -o -q \"$archive\" actionlint.exe -d \"$RUNNER_TEMP/actionlint-bin\" ;; *) tar -xzf \"$archive\" -C \"$RUNNER_TEMP/actionlint-bin\" actionlint ;; esac",
  "          echo \"$RUNNER_TEMP/actionlint-bin\" >> \"$GITHUB_PATH\"",
  // The gate runs a scan tool only from an enrolment under its data root, never from PATH (scan-tool-enrolment.mjs); a gate without
  // enrolment has no such module and needs no step (rightkit#1865).
  "      - name: Enrol the class A scan tools with the gate",
  "        shell: bash",
  "        run: |",
  "          set -euo pipefail",
  // The gate's Mac roots are on /Volumes/D, which a hosted runner has not got, and a gate before @rightkit/release 0.6.97 ignores
  // RIGHTKIT_DATA_ROOT on a Mac host: make the default roots, private to the runner user, so every gate version finds the same ones.
  "          if [ \"$RUNNER_OS\" = macOS ]; then for d in /Volumes/D/.rightkit-managed /Volumes/D/.rustright; do sudo mkdir -p \"$d\"; sudo chown \"$(id -u):$(id -g)\" /Volumes/D \"$d\"; chmod 700 \"$d\"; done; fi",
  "          rk=node_modules/@rightkit/release",
  "          [ -f \"$rk/scan-tool-enrolment.mjs\" ] || exit 0",
  "          root=\"$(node --input-type=module -e \"import { resolveManagedRoots } from './$rk/managed-roots.mjs'; console.log(resolveManagedRoots().gateRoot)\")\"",
  "          for spec in cargo-deny@0.20.2 cargo-audit@0.22.2 shellcheck@0.11.0 actionlint@1.7.12; do",
  "            tool=\"${spec%@*}\"; bin=\"$(command -v \"$tool\")\"",
  // Git Bash on Windows names the file without .exe and as /c/...: the gate spawns the Windows path of the real file.
  "            if command -v cygpath >/dev/null; then [ -f \"$bin.exe\" ] && bin=\"$bin.exe\"; bin=\"$(cygpath -w \"$bin\")\"; fi",
  "            sum=\"$( (sha256sum < \"$bin\" 2>/dev/null || shasum -a 256 < \"$bin\") | cut -d' ' -f1)\"",
  "            node \"$rk/scan-tool-enrolment.mjs\" enroll --data-root \"$root\" --tool \"$tool\" --path \"$bin\" --sha256 \"$sum\" --version \"${spec#*@}\"",
  "          done",
]);

// The door (`rightkit-gate --to preflight`, `rightkit-gate --to compile`) hands its work to the RustRight gate and, with none on the
// host, runs nothing and exits 2; on a hosted runner it also needs GATE_HOME (bogusyogi/rightkit#2264, orthic#36 item 139).
// So every job that calls the door first builds the gate from one pinned commit, the way RightKit's own ci.yml does, and
// names its home: a folder of this run's own, under the runner's temp folder. Pinned by full commit: a checkout of a
// commit id is the verification, and nothing is downloaded but the source and the Go toolchain.
// The commit is the one whose `gate ci` reads the commit's own gate.json (what `right-release sync` writes) and whose
// dispatch the door reads; move it in one place, with the tests, when the gate moves.
export const RUSTRIGHT_GATE = Object.freeze({
  repository: "bogusyogi/rustright",
  commit: "a29ce6bd5e55f1f4ac2633b27d38afd79e62393a",
  setupGo: "actions/setup-go@d8cbb8045d7f43706b9177cceb36c1f91a6644d5",
  goVersion: "1.27.5",
});
export const GATE_ON_RUNNER_STEP_NAME = "Build the pinned RustRight gate and name its home";
// Run with native Node so floor.json has an absolute Windows path even in Git Bash.
// The build cache excludes floor.json. Always pin a fresh checker.
export const GATE_FLOOR_SCRIPT = [
  'const fs = require("node:fs");',
  'const path = require("node:path");',
  'const temp = process.env.RUNNER_TEMP;',
  'if (!path.isAbsolute(temp)) throw new Error("RUNNER_TEMP must be absolute");',
  'const home = path.join(temp, "gate-home");',
  'const check = path.join(temp, "gate-bin", process.platform === "win32" ? "gate-standard.exe" : "gate-standard");',
  'const digest = require("node:crypto").createHash("sha256").update(fs.readFileSync(check)).digest("hex");',
  'fs.mkdirSync(home, { recursive: true });',
  'fs.writeFileSync(path.join(home, "floor.json"), JSON.stringify({ cmd: [check], sha256: [digest] }));',
].join("\n");

export function gateOnRunnerSteps(checkout) {
  return [
    "      - name: Check out the RustRight gate at its pinned commit",
    `        uses: ${checkout}`,
    "        with:",
    `          repository: ${RUSTRIGHT_GATE.repository}`,
    `          ref: ${RUSTRIGHT_GATE.commit}`,
    "          persist-credentials: false",
    "          path: .rustright-gate",
    `      - uses: ${RUSTRIGHT_GATE.setupGo}`,
    "        with:",
    `          go-version: ${JSON.stringify(RUSTRIGHT_GATE.goVersion)}`,
    "          cache: false",
    `      - name: ${GATE_ON_RUNNER_STEP_NAME}`,
    "        shell: bash",
    "        run: |",
    "          set -euo pipefail",
    // Git Bash on Windows: the door looks for the file it is given, so the name carries .exe there.
    "          exe=\"\"; if [ \"$RUNNER_OS\" = Windows ]; then exe=.exe; fi",
    // The door needs the gate's version line to say the pinned commit; a build in a checkout with no .git reads none, so it is named here.
    `          (cd .rustright-gate/qualification-gate/src && go build -trimpath -buildvcs=false -ldflags "-X main.commit=${RUSTRIGHT_GATE.commit}" -o "$RUNNER_TEMP/gate-bin/gate$exe" .)`,
    '          (cd .rustright-gate/qualification-gate/src && go build -trimpath -buildvcs=false -o "$RUNNER_TEMP/gate-bin/gate-standard$exe" ./standard)',
    "          node --input-type=commonjs <<'FLOOR'",
    ...GATE_FLOOR_SCRIPT.split("\n").map((line) => "          " + line),
    "          FLOOR",
    "          node --input-type=commonjs <<'CARGO_SEED'",
    ...("("+seedLocks.toString()+")();").split("\n").map((line) => "          " + line),
    "          CARGO_SEED",
    // The gate's source is not the repository's: it is gone before the door reads the tree.
    "          rm -rf .rustright-gate",
    "          echo \"RK_GATE=$RUNNER_TEMP/gate-bin/gate$exe\" >> \"$GITHUB_ENV\"",
    "          echo \"GATE_HOME=$RUNNER_TEMP/gate-home\" >> \"$GITHUB_ENV\"",
  ];
}

export const CHECK_JOB_LANES = Object.freeze(["ci", "qualification", "package-smoke", "release-candidate", "swift-check", "publish-npm"]);

// Gate-dispatched lanes (GATE-CONTRACT GC-T25): no push, pull request or schedule starts CI. These lanes render only
// `workflow_dispatch`, with the three required string inputs the gate sends (`gh workflow run <wf> --ref <ref> -f request_id=...
// -f expected_sha=... -f expected_tree=...`, rustright qualification-gate dispatch.go). Every checkout of the repository takes
// inputs.expected_sha, and the first step after the check job's checkout stops the job when the tree is not inputs.expected_tree.
// The rust-hybrid release-candidate is a different dispatch contract (version, source_revision, publish) and keeps its own inputs.
export const GATE_DISPATCH_LANES = Object.freeze(["ci", "qualification", "package-smoke", "release-candidate", "swift-check"]);
export const GATE_DISPATCH_INPUTS = Object.freeze([
  Object.freeze({ name: "request_id", description: "The gate's own name for the run that asked" }),
  Object.freeze({ name: "expected_sha", description: "The commit the gate passed on the machine that asked" }),
  Object.freeze({ name: "expected_tree", description: "That commit's tree; a job that checks out anything else stops" }),
]);
export const GATE_REQUEST_ID_PATTERN = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";
export const GATE_EXPECTED_SHA_EXPRESSION = "${{ inputs.expected_sha }}";
export const GATE_RUN_NAME = "${{ github.workflow }} of ${{ inputs.expected_sha }} (request ${{ inputs.request_id }})";
const RUST_HYBRID_RC_DISPATCH = (manifest, lane) => lane === "release-candidate" && manifest.profile === "rust-hybrid";

/** True when the lane's rendered workflow is started only by the gate's dispatch and builds inputs.expected_sha. */
export function gateDispatched(manifest, lane) {
  return GATE_DISPATCH_LANES.includes(lane) && !RUST_HYBRID_RC_DISPATCH(manifest, lane);
}

/** The lines under `on:` of a gate-dispatched lane: `workflow_dispatch` and its inputs, with optional extra inputs after the gate's three. */
export function gateDispatchTrigger(manifest, lane) {
  const lines = ["  workflow_dispatch:", "    inputs:"];
  for (const { name, description } of GATE_DISPATCH_INPUTS) {
    lines.push(`      ${name}:`, `        description: ${JSON.stringify(description)}`, "        type: string", "        required: true");
  }
  if (lane === "release-candidate") {
    lines.push(
      "      source_revision:",
      "        description: \"Optional: when set it must equal expected_sha (the candidate is always built from expected_sha)\"",
      "        type: string",
      "        required: false",
      "        default: \"\"",
    );
  }
  if (lane === "ci" && manifest.profile === "rust-hybrid" && (manifest.ciIncremental === true || manifest.ciSeed)) {
    lines.push(
      "      seed_rust_cache:",
      manifest.ciIncremental === true
        ? "        description: \"Owner-approved seeding only (D15): build cold on this ref when no Rust build cache exists; only the default branch saves it\""
        : "        description: \"Owner-approved seeding only (G16, ciSeed): the one run of the default branch's tip that gets the approved limit and saves the gate's home\"",
      "        type: boolean",
      "        default: false",
    );
  }
  return lines.join("\n");
}

/**
 * The validation step of a gate-dispatched workflow's guard job: the three inputs are checked before any other job starts.
 * Values reach the script only through env, never through the script text. `sourceRevision` adds the node release-candidate's
 * optional source_revision input, which must equal expected_sha. Ends with a newline.
 */
export function gateValidateStep({ sourceRevision = false } = {}) {
  return [
    "      - name: Validate the gate dispatch",
    "        shell: bash",
    "        env:",
    "          RIGHT_GIT_REQUEST_ID: ${{ inputs.request_id }}",
    "          RIGHT_GIT_EXPECTED_SHA: ${{ inputs.expected_sha }}",
    "          RIGHT_GIT_EXPECTED_TREE: ${{ inputs.expected_tree }}",
    ...(sourceRevision ? ["          RIGHT_GIT_SOURCE_REVISION: ${{ inputs.source_revision }}"] : []),
    "        run: |",
    "          set -euo pipefail",
    `          [[ "$RIGHT_GIT_REQUEST_ID" =~ ${GATE_REQUEST_ID_PATTERN} ]] || { echo "::error::right-git: request_id is not a gate request id"; exit 1; }`,
    '          [[ "$RIGHT_GIT_EXPECTED_SHA" =~ ^[0-9a-f]{40}$ ]] || { echo "::error::right-git: expected_sha is not 40 lowercase hex characters"; exit 1; }',
    '          [[ "$RIGHT_GIT_EXPECTED_TREE" =~ ^[0-9a-f]{40}$ ]] || { echo "::error::right-git: expected_tree is not 40 lowercase hex characters"; exit 1; }',
    ...(sourceRevision ? ['          [ -z "$RIGHT_GIT_SOURCE_REVISION" ] || [ "$RIGHT_GIT_SOURCE_REVISION" = "$RIGHT_GIT_EXPECTED_SHA" ] || { echo "::error::right-git: source_revision must equal expected_sha"; exit 1; }'] : []),
    "",
  ].join("\n");
}

/** gateValidateStep for a lane: "" unless the lane is gate-dispatched. */
export function gateDispatchGuardStep(manifest, lane) {
  return gateDispatched(manifest, lane) ? gateValidateStep({ sourceRevision: lane === "release-candidate" }) : "";
}

/** The check job's tree step: stops the job when the checkout is not the commit and tree the gate passed. */
export function gateTreeStep() {
  return [
    "      - name: Verify the checked-out tree is the one the gate passed",
    "        shell: bash",
    "        env:",
    "          RIGHT_GIT_EXPECTED_SHA: ${{ inputs.expected_sha }}",
    "          RIGHT_GIT_EXPECTED_TREE: ${{ inputs.expected_tree }}",
    "        run: |",
    "          set -euo pipefail",
    '          actual_sha="$(git rev-parse HEAD)"',
    '          actual_tree="$(git rev-parse \'HEAD^{tree}\')"',
    '          [ "$actual_sha" = "$RIGHT_GIT_EXPECTED_SHA" ] || { echo "::error::right-git: checked out $actual_sha, not the commit the gate passed ($RIGHT_GIT_EXPECTED_SHA)"; exit 1; }',
    '          [ "$actual_tree" = "$RIGHT_GIT_EXPECTED_TREE" ] || { echo "::error::right-git: tree $actual_tree is not the tree the gate passed ($RIGHT_GIT_EXPECTED_TREE)"; exit 1; }',
  ].join("\n");
}

/**
 * The RightKit check job: the first job of every lane that compiles or tests, so nothing builds or qualifies a tree the
 * check refused. It needs only the private-repo guard; every other job of the workflow needs it (directly in `needs`, or
 * through a job that does). It installs the repository's own dependencies without running their scripts, then runs
 * `rightkit-gate --to preflight --commit HEAD` from the installed @rightkit/release (committed files only: no network, compile or
 * broker), so the repository must depend on a @rightkit/release that has the command. The install is not filtered to
 * @rightkit/release: `pnpm install --filter` selects workspace projects, and in a consumer @rightkit/release is a registry
 * dependency, so the filter matches nothing, installs nothing and exits 0. npm and yarn call the bin by its path because
 * `npm exec` fetches an unknown name from the registry in CI. A release-candidate checks the revision it builds, and
 * publish-npm checks the release tag it builds and publishes. Returns "" for lanes outside CHECK_JOB_LANES; otherwise the
 * job text, ending with a newline.
 */
export function checkJob(manifest, lane = "ci") {
  if (!CHECK_JOB_LANES.includes(lane)) return "";
  const pm = parsePackageManager(manifest.packageManager);
  const rustHybrid = manifest.profile === "rust-hybrid";
  const pins = rustHybrid ? CHECK_ACTION_PINS.sha : lane === "swift-check" ? CHECK_ACTION_PINS.swift : CHECK_ACTION_PINS.tag;
  // The runner of the template's own guard job: the check reads files and needs no platform.
  const runner = rustHybrid || lane === "swift-check" ? "ubuntu-24.04" : "ubuntu-latest";
  // The revision the lane builds: a release-candidate's dispatched (or pushed) commit, the release tag publish-npm publishes.
  // A gate-dispatched lane checks out inputs.expected_sha; a rust-hybrid release-candidate its dispatched source_revision.
  const gated = gateDispatched(manifest, lane);
  const ref = lane === "publish-npm" ? "${{ github.event.release.tag_name }}"
    : gated ? GATE_EXPECTED_SHA_EXPRESSION
      : lane === "release-candidate" ? "${{ inputs.source_revision }}" : null;
  // The same frozen install every other job runs (pm.installCommand), without lifecycle scripts; `--ignore-scripts` is a flag of
  // `pnpm install`, `npm ci` and `yarn install` alike. Only the gate invocation differs per manager.
  const install = `${pm.installCommand} --ignore-scripts`;
  const gate = { pnpm: "pnpm exec rightkit-gate", npm: "./node_modules/.bin/rightkit-gate", yarn: "./node_modules/.bin/rightkit-gate" }[pm.name];
  // The ci job prints the stale-lockfile patch after a failed frozen install; with check first it would never run, so check prints it.
  const lockfilePatch = lane === "ci" ? lockfilePatchStep(manifest) : "";
  return [
    "  check:",
    "    name: preflight",
    "    needs: [private-repo-guard]",
    `    runs-on: ${runner}`,
    "    timeout-minutes: 15",
    "    steps:",
    `      - uses: ${pins.checkout}`,
    "        with:",
    ...(ref ? [`          ref: ${ref}`] : []),
    // Depth 2: the gate's lint-waiver-added rule (G30) compares a commit already on main with its first parent (rightkit#1865).
    "          fetch-depth: 2",
    "          persist-credentials: false",
    // First step after the checkout: nothing else runs on a tree the gate did not pass.
    ...(gated ? [gateTreeStep()] : []),
    // A checkout of a commit is detached, and right-release refuses a detached HEAD: attach it to a local branch named for the
    // dispatched ref (a dispatch used to check out the ref itself, which is attached).
    ...(gated && lane === "ci" ? [
      "      - name: Attach the dispatched commit to a branch for right-release",
      "        shell: bash",
      "        env:",
      "          RIGHT_GIT_REF_NAME: ${{ github.ref_name }}",
      '        run: git switch -C "$RIGHT_GIT_REF_NAME"',
    ] : []),
    // The gate's merge-base rules need the repository's default branch as a remote ref, and a checkout holds only the
    // dispatched commit: fetch it, with enough history for a merge-base. The rust-hybrid release-candidate is always dispatched
    // too, so its check needs it (orthic#36, Legion run 48414260076).
    ...(lane === "ci" || lane === "release-candidate" ? [
      "      - name: Fetch the default branch for the gate's merge-base rules",
      ...(gated ? [] : ["        if: github.event_name == 'workflow_dispatch'"]),
      "        shell: bash",
      "        env:",
      "          RIGHT_GIT_REPO_DEFAULT: ${{ github.event.repository.default_branch }}",
      `        run: git fetch --no-tags --unshallow origin "+refs/heads/$RIGHT_GIT_REPO_DEFAULT:refs/remotes/origin/${manifest.defaultBranch ?? "main"}"`,
    ] : []),
    `      - uses: ${pins.setupNode}`,
    "        with:",
    `          node-version: ${JSON.stringify(String(manifest.matrix.node[0]))}`,
    "          package-manager-cache: false",
    ...(pm.setup ? [pm.setup] : []),
    `      - run: ${install}`,
    ...(lockfilePatch ? lockfilePatch.slice(1).split("\n") : []),
    ...gateOnRunnerSteps(pins.checkout),
    ...CLASS_A_TOOL_STEPS,
    `      - run: ${gate} --to preflight --commit HEAD`,
    "",
  ].join("\n");
}

/**
 * swift.privatePackages: configure step, placed directly before the first step
 * in each opted-in job that builds or tests project code (the ci job, the
 * qualification job, the release-candidate candidate job and the regenerate
 * job). It refuses to overwrite an
 * existing ~/.netrc, writes one machine entry per private host with mode 600,
 * and adds a job-scoped git insteadOf rewrite. The token reaches the step only
 * through env, never through the run script text. Returns "" when unset; the
 * value starts with a newline and has no trailing newline.
 */
export function swiftPrivatePackagesConfigureStep(manifest) {
  const entries = manifest.swift?.privatePackages;
  if (!Array.isArray(entries) || entries.length === 0) return "";
  const env = entries.map((entry, index) => `          RIGHT_GIT_PRIVATE_TOKEN_${index}: \${{ secrets.${entry.secret} }}`);
  const checks = entries.map((entry, index) => `          test -n "$RIGHT_GIT_PRIVATE_TOKEN_${index}" || { echo "::error::right-git: secret ${entry.secret} is unavailable to this run"; exit 1; }`);
  const netrc = entries.map((entry, index) => `          printf 'machine %s\\nlogin x-access-token\\npassword %s\\n' '${entry.host}' "$RIGHT_GIT_PRIVATE_TOKEN_${index}" >> "$HOME/.netrc"`);
  const insteadOf = entries.map((entry, index) => `          git config --global "url.https://x-access-token:$RIGHT_GIT_PRIVATE_TOKEN_${index}@${entry.host}/.insteadOf" "https://${entry.host}/"`);
  return [
    "",
    "      - name: Configure private Swift package access",
    "        shell: bash",
    "        env:",
    ...env,
    "        run: |",
    "          set -euo pipefail",
    "          umask 077",
    ...checks,
    "          test ! -e \"$HOME/.netrc\" || { echo \"::error::right-git: $HOME/.netrc already exists on this runner; refusing to overwrite it\"; exit 1; }",
    "          : > \"$HOME/.netrc\"",
    // The marker follows creation so cleanup removes this file even if a later line fails.
    "          : > \"$RUNNER_TEMP/right-git-private-netrc\"",
    ...netrc,
    "          chmod 600 \"$HOME/.netrc\"",
    ...insteadOf,
  ].join("\n");
}

/**
 * swift.privatePackages: cleanup step, rendered after the last step that builds
 * or tests project code in the same job (the end of the ci job; before any
 * push or upload elsewhere) and run even after a failed build. It only removes
 * what the configure step created (the marker file), so a cancelled run never
 * deletes a pre-existing ~/.netrc. Returns "" when unset; same newline convention as the configure step.
 */
export function swiftPrivatePackagesCleanupStep(manifest) {
  const entries = manifest.swift?.privatePackages;
  if (!Array.isArray(entries) || entries.length === 0) return "";
  const env = entries.map((entry, index) => `          RIGHT_GIT_PRIVATE_TOKEN_${index}: \${{ secrets.${entry.secret} }}`);
  const removals = entries.map((entry, index) => `            git config --global --remove-section "url.https://x-access-token:$RIGHT_GIT_PRIVATE_TOKEN_${index}@${entry.host}/" || true`);
  return [
    "",
    "      - name: Remove private Swift package access",
    "        if: ${{ always() }}",
    "        shell: bash",
    "        env:",
    ...env,
    "        run: |",
    "          if [ -f \"$RUNNER_TEMP/right-git-private-netrc\" ]; then",
    "            rm -f \"$HOME/.netrc\"",
    ...removals,
    "            rm -f \"$RUNNER_TEMP/right-git-private-netrc\"",
    "          fi",
  ].join("\n");
}

/** The ci job's needs and its one door step (rightkit-gate --to compile), run by the repository's package manager. */
function gateShardContext(manifest, pm) {
  const door = { pnpm: "pnpm exec rightkit-gate", npm: "./node_modules/.bin/rightkit-gate", yarn: "./node_modules/.bin/rightkit-gate" }[pm.name];
  return { CI_NEEDS: "[private-repo-guard, check]", CI_SHARD_KEY: "", GATE_DOOR: `${door} --to compile`, CI_QUICK_JOB: "", CI_SUMMARY_JOB: "" };
}

/**
 * Optional QA evidence upload, rendered after the rust-hybrid gate step.
 * Returns "" when qaEvidencePath is unset, so the rendered workflow stays
 * byte-identical to a manifest without the key.
 */
export function qaEvidenceStep(manifest) {
  if (manifest.qaEvidencePath === undefined) return "";
  const retentionDays = manifest.qaEvidenceRetentionDays ?? QA_EVIDENCE_DEFAULT_RETENTION_DAYS;
  return [
    "      - name: Upload QA evidence",
    "        if: always()",
    `        uses: ${UPLOAD_ARTIFACT_PIN}`,
    "        with:",
    `          name: qa-evidence-\${{ matrix.os || runner.os }}${gateShardIds(manifest).length > 0 ? "-${{ matrix.shard }}" : ""}-\${{ github.run_attempt }}`,
    `          path: \${{ runner.temp }}/${manifest.qaEvidencePath}`,
    `          retention-days: ${retentionDays}`,
    "          if-no-files-found: ignore",
    "",
  ].join("\n");
}

export function buildRenderContext(manifest, repoPath, lane = "ci") {
  const pm = parsePackageManager(manifest.packageManager);
  const projectName = deriveProjectName(repoPath);
  const artifactPrefix = projectName.toLowerCase().replace(/[^a-z0-9-]+/g, "-");
  const rustWorkspaces = manifest.rustCache?.workspaces ?? ["engine"];
  const configuredWindowsRunner = manifest.matrix.os.find((runner) => runner.startsWith("windows-"));
  const ciOs = configuredWindowsRunner ?? manifest.matrix.os[0];
  const ciMatrixOs = manifest.ciAllOs === true
    ? [
      "        # ciAllOs: the gate runs on every matrix.os runner, in declared order.",
      `        os: ${yamlFlowStringList(manifest.matrix.os)}`,
    ]
    : [
      "        # Full validation stays on one declared runner; prefer configured",
      "        # Windows when available, otherwise preserve first configured OS.",
      `        os: ${yamlFlowStringList([ciOs])}`,
    ];

  const shardIds = gateShardIds(manifest);
  if (shardIds.length > 0) ciMatrixOs.push(`        shard: ${yamlFlowStringList(shardIds)}`);
  const cacheKeyLine = rustCacheKeyLine(manifest, lane);
  const context = {
    OS_MATRIX: yamlFlowStringList(manifest.matrix.os),
    CI_MATRIX_OS: ciMatrixOs.join("\n"),
    NODE_MATRIX: yamlFlowStringList(manifest.matrix.node),
    NODE_PUBLISH_VERSION: JSON.stringify(String(manifest.matrix.node[0])),
    PM_NAME: pm.name,
    PM_VERSION: pm.version,
    PM_CACHE: pm.name,
    INSTALL_COMMAND: pm.installCommand,
    PM_RUN: pm.runPrefix,
    PACKAGE_MANAGER_SETUP: pm.setup,
    ARTIFACT_PREFIX: artifactPrefix,
    DEFAULT_BRANCH: manifest.defaultBranch ?? "main",
    TEMPLATE_VERSION: manifest.templateVersion,
    RUST_CACHE_WORKSPACES: rustWorkspaces.map((workspace) => `            ${workspace} -> target`).join("\n"),
    RUST_REQUIRED_FOR_GATE: manifest.rustCache?.requiredForGate === true ? "true" : "false",
    WINDOWS_SIGNING_JOB: windowsSigningJob(manifest, pm, artifactPrefix),
    MACOS_SIGNING_JOB: macosSigningJob(manifest, pm, artifactPrefix),
    RELEASE_CHAIN_JOBS: releaseChainJobs(manifest, pm, artifactPrefix),
    OWNERSHIP_STEP: ownershipStep(manifest, lane),
    PNPM_LOCK_PATCH_STEP: lockfilePatchStep(manifest),
    SWIFT_PRIVATE_CONFIGURE_STEP: swiftPrivatePackagesConfigureStep(manifest),
    SWIFT_PRIVATE_CLEANUP_STEP: swiftPrivatePackagesCleanupStep(manifest),
    QA_EVIDENCE_STEP: qaEvidenceStep(manifest),
    CI_DERIVED_DATA_STEP: derivedDataStep(manifest),
    // Default-branch dispatches are never cancelled by the workflow-level group: the `supersede` job decides
    // (queue mode: nobody cancels them). Dispatches on other refs keep cancelling an older run of the same commit.
    CI_CANCEL_IN_PROGRESS: CI_CANCEL_MAIN_QUEUE_EXPRESSION,
    // swift-check has no supersede job: it keeps cancelling superseded runs unless queue mode is set.
    CI_SWIFT_CANCEL_IN_PROGRESS: manifest.concurrency?.mainPushes === "queue" ? CI_CANCEL_MAIN_QUEUE_EXPRESSION : "true",
    CI_SWIFT_CONCURRENCY_GROUP: manifest.concurrency?.mainPushes === "queue" ? CI_GROUP_PER_REF : CI_GROUP_PER_SHA,
    GATE_DISPATCH_TRIGGER: gateDispatchTrigger(manifest, lane),
    GATE_DISPATCH_GUARD_STEP: gateDispatchGuardStep(manifest, lane),
    GATE_RUN_NAME,
    CI_CONCURRENCY_COMMENT: manifest.concurrency?.mainPushes === "queue"
      ? `# concurrency.mainPushes queue, recorded exception to one CI run per repo: ${manifest.concurrency.reason.trim()}\n`
      : "",
    CI_CONCURRENCY_GROUP: manifest.concurrency?.mainPushes === "queue" ? CI_GROUP_PER_REF : CI_GROUP_SUPERSEDE,
    CHECK_JOB: checkJob(manifest, lane),
    // The door's compile stage runs class A first on the job's own runner, so that runner needs the gate and class A's pinned tools too.
    // The rust-hybrid ci cache fragment already bootstrapped the gate once so
    // it could query paths before restoring. Other jobs still bootstrap here.
    CLASS_A_TOOLS_STEP: `\n${[...(manifest.profile === "rust-hybrid" && lane === "ci" ? [] : gateOnRunnerSteps(CHECK_ACTION_PINS.sha.checkout)), ...CLASS_A_TOOL_STEPS].join("\n")}`,
    CI_SUPERSEDE_JOB: manifest.concurrency?.mainPushes === "queue" ? "" : supersedeJob(manifest),
    CI_JOB_CONCURRENCY: manifest.concurrency?.mainPushes === "queue" ? "" : ciJobConcurrency(manifest),
    ...gateShardContext(manifest, pm),
    RUST_CACHE_KEY: cacheKeyLine ? `${cacheKeyLine}\n` : "",
    CI_GATE_HOME_RESTORE: ciGateHomeRestore(manifest, artifactPrefix, rustWorkspaces),
    CI_JOB_TIMEOUT_MINUTES: ciJobTimeoutMinutes(manifest),
    CI_SEED_EXPIRY_STEP: ciSeedExpiryStep(manifest),
    CI_GATE_HOME_SAVE: ciGateHomeSave(artifactPrefix),
    CI_GATE_HOME_PRUNE_JOB: ciGateHomePruneJob(artifactPrefix),
    GATE_HOME_RESTORE_ONLY: gateHomeRestoreOnly(artifactPrefix),
  };

  // Every key below is populated ONLY when its source manifest section is
  // actually present — mirroring the publish.npm/homebrew/winget pattern.
  // This keeps the fail-closed check just below honest: a key that is
  // legitimately inapplicable to this manifest (e.g. CANDIDATE_* for a
  // non-rust-hybrid manifest, GATE_PATH for a non-rust-hybrid profile) is
  // simply ABSENT from the context rather than present-with-undefined, so
  // render.mjs's own `Object.hasOwn` check does the right thing if a
  // template ever references a token this manifest didn't opt into.
  if (manifest.swift?.check) {
    const check = manifest.swift.check;
    Object.assign(context, {
      SWIFT_CHECK_RUNNER: check.runner,
      SWIFT_CHECK_XCODE_VERSION: check.xcodeVersion,
      SWIFT_CHECK_DIRECTORY: check.projectDirectory,
      SWIFT_CHECK_SPEC: check.spec,
      SWIFT_CHECK_PROJECT: check.project,
      SWIFT_CHECK_SCHEME: check.scheme,
      SWIFT_CHECK_XCODEGEN_VERSION: check.xcodegenVersion,
    });
  }
  if (manifest.gate) {
    context.GATE_PATH = manifest.gate.path;
  }
  if (manifest.regenerate) {
    context.REGENERATE_SCRIPT = manifest.regenerate.script;
  }
  if (manifest.signExisting && lane === "sign-existing") {
    context.SIGN_EXISTING_JOB = signExistingJob(manifest);
  }
  if (manifest.candidate) {
    context.CANDIDATE_BUILD_SCRIPT = manifest.candidate.buildScript;
    context.CANDIDATE_CHECK_SCRIPT = manifest.candidate.checkScript;
    context.CANDIDATE_ARTIFACT_ROOT = manifest.candidate.artifactRoot;
    context.CANDIDATE_OS_MATRIX = yamlFlowStringList(manifest.candidate.os ?? manifest.matrix.os);
    context.CANDIDATE_MATRIX = candidateMatrix(manifest);
    // admissionScript & stageSummaryScript are required candidate fields
    // (see validateManifest) whenever release-candidate is configured at
    // all — the admission job and the candidate job's stage-summary steps
    // are unconditional parts of the rendered template, independent of
    // signing/releaseChain.
    context.RELEASE_ADMISSION_SCRIPT = manifest.candidate.admissionScript;
    context.RELEASE_STAGE_SUMMARY_SCRIPT = manifest.candidate.stageSummaryScript;
  }

  if (manifest.publish?.npm) {
    context.NPM_PROVENANCE_FLAG = manifest.publish.npm.provenance ? " --provenance" : "";
  }
  if (manifest.publish?.homebrew) {
    context.HOMEBREW_TAP = manifest.publish.homebrew.tap;
    context.HOMEBREW_FORMULA_NAME = manifest.publish.homebrew.formulaName;
  }
  if (manifest.publish?.winget) {
    context.WINGET_PACKAGE_IDENTIFIER = manifest.publish.winget.packageIdentifier;
  }

  // F-undefined-script fix: render.mjs's `Object.hasOwn` check only proves a
  // key EXISTS in the context — it does not prove the key resolved to a real
  // value. Every field above that is sourced from an optional manifest path
  // (candidate.*, candidate.releaseChain.* via the job-builder functions,
  // gate.path) must resolve to a real string once its guarding `if` above
  // decided the section applies; a bug in one of those guards (or a
  // mis-nested manifest field) must fail the render loudly here rather than
  // silently emit a literal "undefined" into a workflow file that GitHub
  // Actions will then try to execute as a real step (e.g. `run: pnpm run
  // undefined`).
  for (const [key, value] of Object.entries(context)) {
    if (value === undefined || value === null) {
      throw new Error(`buildRenderContext: placeholder \${${key}} resolved to ${value} — check the manifest's candidate/releaseChain/gate/publish configuration`);
    }
  }

  return context;
}

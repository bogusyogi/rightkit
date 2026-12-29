import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { workerDir } from "../index.js";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PACKAGE_JSON = JSON.parse(fs.readFileSync(path.join(PACKAGE_ROOT, "package.json"), "utf8"));

function readJson(rel) {
  return JSON.parse(fs.readFileSync(path.join(PACKAGE_ROOT, rel), "utf8"));
}

function findPython() {
  const candidates = process.platform === "win32"
    ? [["py", ["-3"]], ["python3", []], ["python", []]]
    : [["python3", []], ["python", []]];
  for (const [cmd, prefix] of candidates) {
    const probe = spawnSync(cmd, [...prefix, "-c", "import sys; assert sys.version_info >= (3, 9)"], {
      encoding: "utf8",
      windowsHide: true,
    });
    if (!probe.error && probe.status === 0) return { cmd, prefix };
  }
  return null;
}

function runPython(py, script, extraEnv = {}) {
  return spawnSync(py.cmd, [...py.prefix, "-B", "-c", script], {
    encoding: "utf8",
    windowsHide: true,
    env: { ...process.env, PYTHONDONTWRITEBYTECODE: "1", PYTHONPATH: workerDir, ...extraEnv },
  });
}

test("workerDir points to shipped worker source without retired worker/tests", () => {
  assert.equal(path.isAbsolute(workerDir), true);
  assert.equal(fs.realpathSync(workerDir), fs.realpathSync(path.join(PACKAGE_ROOT, "worker")));
  assert.equal(fs.existsSync(path.join(workerDir, "render_job.py")), true);
  assert.equal(fs.existsSync(path.join(workerDir, "worker-manifest.json")), true);
  assert.equal(fs.existsSync(path.join(workerDir, "recipes", "manifest.json")), true);
  assert.equal(fs.existsSync(path.join(workerDir, "renderright", "contract.py")), true);
  assert.equal(fs.existsSync(path.join(workerDir, "renderright", "worker.py")), true);
  // Regression for 0.1.2: unit tests under worker/tests were removed from the shipped package.
  assert.equal(fs.existsSync(path.join(workerDir, "tests")), false);
});

test("all exported job protocol schemas exist, parse as draft 2020-12 and agree on enums", () => {
  const expectedSchemas = [
    "./schemas/job.schema.json",
    "./schemas/result-manifest.schema.json",
    "./schemas/shot-manifest.schema.json",
    "./schemas/worker-manifest.schema.json",
  ];
  for (const key of expectedSchemas) {
    assert.equal(PACKAGE_JSON.exports[key], key, `package.json exports must list ${key}`);
    const schema = readJson(key.slice(2));
    assert.equal(schema.$schema, "https://json-schema.org/draft/2020-12/schema");
    assert.match(schema.$id, /^urn:renderright:[a-z-]+\.schema\.json$/);
    assert.equal(schema.type, "object");
  }

  const jobSchema = readJson("schemas/job.schema.json");
  const resultSchema = readJson("schemas/result-manifest.schema.json");
  const shotSchema = readJson("schemas/shot-manifest.schema.json");
  const recipesManifest = readJson("worker/recipes/manifest.json");

  const jobRecipes = new Set(jobSchema.properties.recipe.enum);
  const manifestRecipes = new Set(Object.keys(recipesManifest.recipes));
  assert.deepEqual(manifestRecipes, jobRecipes);

  for (const id of resultSchema.properties.recipe.properties.id.enum) {
    assert.equal(jobRecipes.has(id), true, `result-manifest recipe ${id} must be in job.schema.json`);
  }
  for (const id of shotSchema.properties.recipe.properties.id.enum) {
    assert.equal(jobRecipes.has(id), true, `shot-manifest recipe ${id} must be in job.schema.json`);
  }
});

test("worker-manifest.json satisfies worker-manifest.schema.json and references existing files", () => {
  const schema = readJson("schemas/worker-manifest.schema.json");
  const manifest = readJson("worker/worker-manifest.json");

  for (const field of schema.required) {
    assert.ok(Object.hasOwn(manifest, field), `worker-manifest missing required field ${field}`);
  }
  const allowedKeys = new Set(Object.keys(schema.properties));
  for (const key of Object.keys(manifest)) {
    assert.ok(allowedKeys.has(key), `unexpected worker-manifest field ${key}`);
  }

  assert.equal(manifest.schema, schema.properties.schema.const);
  assert.equal(manifest.name, schema.properties.name.const);
  assert.match(manifest.version, new RegExp(schema.properties.version.pattern));
  assert.equal(manifest.protocol, schema.properties.protocol.const);
  assert.equal(manifest.license, schema.properties.license.const);
  assert.equal(manifest.entry, schema.properties.entry.const);
  assert.equal(manifest.recipes, schema.properties.recipes.const);
  assert.match(manifest.blender.version, new RegExp(schema.properties.blender.properties.version.pattern));
  assert.equal(typeof manifest.blender.qualification, "string");

  assert.equal(fs.existsSync(path.join(workerDir, manifest.entry)), true);
  assert.equal(fs.existsSync(path.join(workerDir, manifest.recipes)), true);
  assert.equal(fs.existsSync(path.join(workerDir, manifest.blender.qualification)), true);
});

test("assets override variable is RIGHTKIT_BLENDER_ASSETS_DIR and recipe JSON fixtures parse cleanly", () => {
  const editorial = fs.readFileSync(path.join(workerDir, "renderright", "editorial_look.py"), "utf8");
  assert.match(editorial, /ASSETS_ENV\s*=\s*"RIGHTKIT_BLENDER_ASSETS_DIR"/);
  assert.doesNotMatch(editorial, /GENRIGHT_BLENDER_ASSETS_DIR/);

  const draft = readJson("worker/recipes/fenrir-editorial-draft.json");
  const sample = readJson("worker/recipes/samples/fenrir-sample-product.json");
  assert.equal(typeof draft, "object");
  assert.equal(typeof sample, "object");
});

test("contract.py normalize_job, validate_output_path, canonical_hash and atomic_json enforce job protocol", () => {
  const py = findPython();
  assert.ok(py, "Python 3.9+ must be available to verify renderright.contract");

  const tempRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-blender-worker-")));
  try {
    const srcDir = path.join(tempRoot, "inputs");
    const outDir = path.join(tempRoot, "outputs");
    fs.mkdirSync(srcDir, { recursive: true });
    fs.mkdirSync(outDir, { recursive: true });
    const glbPath = path.join(srcDir, "part.glb");
    fs.writeFileSync(glbPath, "glTF");

    const script = `
import json, os, sys
from renderright.contract import (
    ContractError, RECIPES, LOOK_PROFILE, LOOK_PROFILE_ALIASES,
    normalize_job, validate_output_path, canonical_hash, atomic_json,
)

worker_root = os.environ["RK_WORKER_ROOT"]
glb = os.environ["RK_GLB"]
out_dir = os.environ["RK_OUT_DIR"]
src_dir = os.environ["RK_SRC_DIR"]

# 1. Valid probe job normalizes defaults and reduces fps with gcd
norm, _ = normalize_job({
    "schema": 1, "job_id": "probe-1", "kind": "image", "recipe": "probe",
    "output_dir": out_dir, "params": {"fps": {"num": 60, "den": 2}},
}, worker_root)
assert norm["params"]["fps"] == {"num": 30, "den": 1}, norm["params"]["fps"]
assert norm["params"]["frame_count"] == 1

# 2. Legacy look_profile alias maps to canonical LOOK_PROFILE
norm_look, _ = normalize_job({
    "schema": 1, "job_id": "lookdev-1", "kind": "authoring", "recipe": "lookdev",
    "source": glb, "output_dir": out_dir,
    "params": {"look_profile": "fenrir_premium_v1", "env": "studio_dark", "samples": 96},
}, worker_root)
assert norm_look["params"]["look_profile"] == LOOK_PROFILE
assert norm_look["params"]["denoise"] is False

# 3. Rejection cases
bad_cases = [
    ("schema", {"schema": 2, "job_id": "a", "kind": "image", "recipe": "probe", "output_dir": out_dir, "params": {}}),
    ("job_id", {"schema": 1, "job_id": "../escape", "kind": "image", "recipe": "probe", "output_dir": out_dir, "params": {}}),
    ("kind_mismatch", {"schema": 1, "job_id": "a", "kind": "video", "recipe": "hero", "source": glb, "output_dir": out_dir, "params": {}}),
    ("probe_source", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "probe", "source": glb, "output_dir": out_dir, "params": {}}),
    ("relative_outdir", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "probe", "output_dir": "relative/out", "params": {}}),
    ("non_glb_source", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "hero", "source": os.path.join(src_dir, "part.obj"), "output_dir": out_dir, "params": {}}),
    ("missing_glb", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "hero", "source": os.path.join(src_dir, "missing.glb"), "output_dir": out_dir, "params": {}}),
    ("source_inside_output", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "hero", "source": glb, "output_dir": os.path.dirname(glb), "params": {}}),
    ("odd_h264", {"schema": 1, "job_id": "a", "kind": "video", "recipe": "turntable", "source": glb, "output_dir": out_dir, "params": {"width": 1281, "height": 720, "transparent": False}}),
    ("exploded_mechanism", {"schema": 1, "job_id": "a", "kind": "video", "recipe": "exploded", "source": glb, "output_dir": out_dir, "params": {}}),
    ("authoring_low_samples", {"schema": 1, "job_id": "a", "kind": "authoring", "recipe": "swatch", "output_dir": out_dir, "params": {"samples": 32, "env": "studio_dark"}}),
    ("authoring_denoise", {"schema": 1, "job_id": "a", "kind": "authoring", "recipe": "swatch", "output_dir": out_dir, "params": {"samples": 96, "env": "studio_dark", "denoise": True}}),
    ("bad_material", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "hero", "source": glb, "output_dir": out_dir, "params": {"material_recipe": "unapproved_chrome"}}),
    ("bad_camera", {"schema": 1, "job_id": "a", "kind": "image", "recipe": "hero", "source": glb, "output_dir": out_dir, "params": {"camera": {"lens_mm": 500}}}),
    ("shot_id_wrong_recipe", {"schema": 1, "job_id": "a", "kind": "video", "recipe": "turntable", "source": glb, "output_dir": out_dir, "params": {"shot_id": "hero"}}),
    ("shot_range_overflow", {"schema": 1, "job_id": "a", "kind": "video", "recipe": "film", "source": glb, "output_dir": out_dir, "params": {"shot_id": "hero", "frame_count": 50, "shot_start_frame": 60, "source_frame_count": 100}}),
]
for label, bad in bad_cases:
    try:
        normalize_job(bad, worker_root)
    except ContractError:
        pass
    else:
        raise AssertionError("expected ContractError for " + label)

# 4. validate_output_path blocks traversal and absolute paths
ok_path = validate_output_path(out_dir, "frames/f001.png")
assert ok_path.startswith(os.path.realpath(out_dir))
for bad_rel in ["../escape.png", os.path.join(out_dir, "abs.png")]:
    try:
        validate_output_path(out_dir, bad_rel)
    except ContractError:
        pass
    else:
        raise AssertionError("expected ContractError for " + bad_rel)

# 5. canonical_hash is key-order invariant; atomic_json writes cleanly
assert canonical_hash({"b": 1, "a": [2, 3]}) == canonical_hash({"a": [2, 3], "b": 1})
manifest_out = os.path.join(out_dir, "nested", "result.json")
atomic_json(manifest_out, {"z": 1, "a": 2})
with open(manifest_out, encoding="utf-8") as f:
    assert json.load(f) == {"a": 2, "z": 1}

print(json.dumps({
    "recipes": sorted(RECIPES),
    "look_profiles": sorted([LOOK_PROFILE, *LOOK_PROFILE_ALIASES.keys()]),
}))
`;

    const res = runPython(py, script, {
      RK_WORKER_ROOT: workerDir,
      RK_GLB: glbPath,
      RK_OUT_DIR: outDir,
      RK_SRC_DIR: srcDir,
    });
    assert.equal(res.status, 0, `contract.py check failed:\nstdout: ${res.stdout}\nstderr: ${res.stderr}`);

    const report = JSON.parse(res.stdout.trim());
    const jobSchema = readJson("schemas/job.schema.json");
    assert.deepEqual(report.recipes, [...jobSchema.properties.recipe.enum].sort());
    assert.deepEqual(report.look_profiles, [...jobSchema.properties.params.properties.look_profile.enum].sort());
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

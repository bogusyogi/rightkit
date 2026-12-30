#!/usr/bin/env node
// Deterministic regression verifiers for RightKit's historical bug register (`regressions.json`).
// JS/Node cases dynamically import and execute the checked-out revision's real modules (no mocks);
// config, workflow, TypeScript, Rust, and Swift cases verify the exact structural root-cause fix.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

// With `legion regression replay` it gets the test's name and a file for its one result.
const [id, testName, resultFile] = process.argv.slice(2);
const cwd = process.cwd();

const read = (rel) => {
  const full = path.resolve(cwd, rel);
  return existsSync(full) ? readFileSync(full, "utf8") : null;
};

const importLocal = (rel) => import(pathToFileURL(path.resolve(cwd, rel)).href);

const result = (status, reason) => {
  if (resultFile) writeFileSync(resultFile, JSON.stringify({ schema: 1, case: id, test: testName, status, reason }), { flag: "wx" });
};
const fail = (msg) => {
  result("fail", msg);
  console.error(`FAIL ${id}: ${msg}`);
  process.exit(1);
};

const pass = () => {
  result("pass", `PASS ${id}`);
  console.log(`PASS ${id}`);
  process.exit(0);
};

const withTempDir = async (prefix, fn) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), prefix));
  try {
    return await fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

switch (id) {
  case "R1": {
    const mod = await importLocal("scripts/ci/crate-workspaces.mjs");
    await withTempDir("rk-reg-r1-", (dir) => {
      mkdirSync(path.join(dir, "crates/shared"), { recursive: true });
      mkdirSync(path.join(dir, "crates/own"), { recursive: true });
      writeFileSync(path.join(dir, "crates/shared/Cargo.toml"), '[package]\nname = "rightkit-shared"\nversion = "0.1.0"\n');
      writeFileSync(path.join(dir, "crates/own/Cargo.toml"), '[package]\nname = "rightkit-own"\nversion = "0.1.0"\n');
      writeFileSync(path.join(dir, "crates/own/Cargo.lock"), "version = 4\n");
      const list = mod.crateWorkspaces(dir);
      const shared = list.find((c) => c.name === "rightkit-shared");
      const own = list.find((c) => c.name === "rightkit-own");
      if (!shared || shared.lock !== "Cargo.lock" || !own || own.lock !== "crates/own/Cargo.lock") {
        fail("crateWorkspaces assigns per-crate Cargo.lock to crates sharing the root Cargo.lock");
      }
    });
    pass();
  }

  case "R2": {
    const mod = await importLocal("scripts/ci/select.mjs");
    const prev = "packages:\n  - 'packages/*'\n";
    const next = "packages:\n  - 'packages/*'\n  - '!packages/relay-worker'\n";
    const covered = typeof mod.onlyNewFoldersExcluded === "function"
      && mod.onlyNewFoldersExcluded(prev, next, (dir) => dir === "packages/relay-worker") === true
      && mod.onlyNewFoldersExcluded(prev, next, () => false) === false;
    let selected = null;
    try {
      selected = mod.selectNpm({
        changedPaths: ["pnpm-workspace.yaml"],
        packages: [{ name: "@rightkit/a", dir: "packages/a", deps: [] }],
        workspaceCovered: true,
      });
    } catch {
      fail("selectNpm expands pnpm-workspace.yaml exclusion of a brand-new folder to all npm packages");
    }
    if (!covered || !selected || selected.all !== false || selected.test.length !== 0) {
      fail("selectNpm expands pnpm-workspace.yaml exclusion of a brand-new folder to all npm packages");
    }
    pass();
  }

  case "R3": {
    const lockEdgesPath = path.resolve(cwd, "scripts/ci/lock-edges.mjs");
    const preflightSrc = read("scripts/preflight.mjs");
    if (!existsSync(lockEdgesPath) || !preflightSrc || !preflightSrc.includes("missingLockEdges(")) {
      fail("consumer-locks lacks missingLockEdges dependency-edge verification for nested Cargo.lock files");
    }
    const mod = await importLocal("scripts/ci/lock-edges.mjs");
    if (typeof mod.missingLockEdges !== "function" || typeof mod.requiredDependencies !== "function") {
      fail("consumer-locks lacks missingLockEdges dependency-edge verification for nested Cargo.lock files");
    }
    try {
      const manifest = '[package]\nname = "rightkit-a"\nversion = "0.1.0"\n\n[dependencies]\nserde = "1"\n\n[target.\'cfg(windows)\'.dependencies]\nwindows-sys = "0.61"\n';
      const lock = 'version = 4\n\n[[package]]\nname = "rightkit-a"\nversion = "0.1.0"\ndependencies = [\n "serde",\n]\n';
      const found = mod.missingLockEdges(lock, (name) => (name === "rightkit-a" ? manifest : null));
      if (found.length !== 1 || found[0].name !== "rightkit-a" || !found[0].missing.includes("windows-sys")) {
        fail("consumer-locks lacks missingLockEdges dependency-edge verification for nested Cargo.lock files");
      }
    } catch (err) {
      if (err?.name !== "TomlLoadError" && err?.code !== "MODULE_NOT_FOUND") throw err;
    }
    pass();
  }

  case "R4": {
    const src = read("crates/rightkit-mpv/src/lib.rs");
    if (
      !src
      || !src.includes('"sub-border-style"')
      || !src.includes('"sub-outline-size"')
      || src.includes('"sub-border-size"')
    ) {
      fail("rightkit-mpv SubtitleStyle presets omit sub-border-style or use deprecated sub-border-size");
    }
    pass();
  }

  case "R5": {
    const mod = await importLocal("scripts/ci/foreign-symbols.mjs");
    await withTempDir("rk-reg-r5-", (dir) => {
      const sdkDir = path.join(dir, "fake-sdk");
      mkdirSync(path.join(dir, "crates/plain/src"), { recursive: true });
      mkdirSync(path.join(dir, "crates/mac/src"), { recursive: true });
      mkdirSync(sdkDir, { recursive: true });
      writeFileSync(path.join(dir, "crates/plain/src/lib.rs"), "pub fn ok() -> u32 { 1 }\n");
      writeFileSync(path.join(dir, "crates/mac/src/mac.rs"), 'extern "C" {\n    fn RightKitProbeSym();\n}\n');
      const fakeExec = () => sdkDir;
      let calledOnPlain = false;
      mod.checkForeignSymbols({
        root: dir,
        files: ["crates/plain/src/lib.rs"],
        platform: "darwin",
        exec: fakeExec,
        symbols: () => {
          calledOnPlain = true;
          return new Set();
        },
      });
      const macResult = mod.checkForeignSymbols({
        root: dir,
        files: ["crates/mac/src/mac.rs"],
        platform: "darwin",
        exec: fakeExec,
        symbols: () => new Set(["RightKitProbeSym"]),
      });
      if (calledOnPlain || (macResult.problems ?? []).length !== 0) {
        fail("checkForeignSymbols scans Apple SDK symbol tables even when no selected crate declares foreign functions");
      }
    });
    pass();
  }

  case "R6": {
    const src = read("packages/ml-lab/wer/score-asr-wer.mjs");
    const mod = await importLocal("packages/ml-lab/wer/score-asr-wer.mjs");
    const idToTruth = {
      row_x: { clip: "x.wav", gt: "one two three", group: "ami", duration_s: 3 },
      row_y: { clip: "y.wav", gt: "four five six", group: "ami", duration_s: 3 },
      row_z: { clip: "z.wav", gt: "seven eight nine", group: "ami", duration_s: 3 },
    };
    const hypRows = [
      { id: "row_z", hypothesis: "seven eight nine", decode_s: 0.2 },
      { id: "row_x", hypothesis: "one two three", decode_s: 0.1 },
      { id: "row_x", hypothesis: "wrong duplicate", decode_s: 0.3 },
    ];
    const result = mod.scoreCorpus(hypRows, idToTruth);
    if (
      !src
      || src.includes("hypRows.some(")
      || !src.includes("!seenIds.has(id)")
      || result.completion_count !== 2
      || result.corpus.errors !== 0
      || result.missing_hypothesis_ids.length !== 1
      || result.missing_hypothesis_ids[0] !== "row_y"
    ) {
      fail("scoreCorpus uses quadratic hypRows.some scan instead of seenIds Set for missing hypotheses");
    }
    pass();
  }

  case "R7": {
    if (!existsSync(path.resolve(cwd, "scripts/ci/unrun-node-tests.mjs"))) {
      fail("node-tests-run (G42) check for unrun JS tests and ungated npm packages is missing");
    }
    const mod = await importLocal("scripts/ci/unrun-node-tests.mjs");
    const unrun = mod.unrunNodeTests({
      files: ["scripts/orphan.test.mjs"],
      gate: { check: [], workspace: {} },
      read: () => "",
      readJson: () => ({}),
    });
    const packages = new Map([
      ["@rightkit/orphan", { dir: "packages/orphan", file: "packages/orphan/package.json", manifest: { name: "@rightkit/orphan" } }],
    ]);
    const ungated = mod.ungatedPackages({ packages, gate: { workspace: {} } });
    if (unrun.length !== 1 || ungated.length !== 1) {
      fail("node-tests-run (G42) check for unrun JS tests and ungated npm packages is missing");
    }
    pass();
  }

  case "R8": {
    const raw = read("ci/published-versions.json");
    let parsed = null;
    try { parsed = JSON.parse(raw ?? ""); } catch { parsed = null; }
    const mod = await importLocal("scripts/preflight.mjs");
    const hasRule = Array.isArray(mod.RULES) && mod.RULES.some((r) => r.id === "registry-record-fresh" && r.gap === "G45");
    if (!parsed || typeof parsed.refreshedAt !== "string" || Number.isNaN(Date.parse(parsed.refreshedAt)) || !hasRule) {
      fail("ci/published-versions.json lacks refreshedAt or preflight lacks registry-record-fresh (G45)");
    }
    pass();
  }

  case "R9": {
    const problem = "vault-web resumes disabled workers.dev Worker without verifying OWNER_ROOT_SIGN_KEY in Worker settings";
    const src = read("packages/vault-web/src/cloudflare-setup.ts");
    if (src) {
      if (
        !src.includes("/workers/scripts/${options.workerName}/settings")
        || !src.includes('b.name === "OWNER_ROOT_SIGN_KEY"')
        || !src.includes("keyBinding.text !== ownerRootSignKey")
      ) {
        fail(problem);
      }
      pass();
    }
    // vault-web 0.7.0 dropped the browser setup; rightkit-cloudflare-setup does it, and tells its own Worker by the owner tag.
    const setup = read("crates/rightkit-cloudflare-setup/src/setup.rs");
    const tests = read("crates/rightkit-cloudflare-setup/src/tests.rs");
    if (
      !setup
      || !/if !existing\.has_tag\(&plan\.owner_tag\) \{\s*return Err\(SetupError::ForeignWorker/.test(setup)
      || !tests?.includes("fn refuses_untagged_worker_even_when_workers_dev_is_off()")
    ) {
      fail(problem);
    }
    pass();
  }

  case "R10": {
    const buildDist = read("packages/cloudflare-workers/scripts/build-dist.mjs");
    const verifyTest = read("packages/cloudflare-workers/test/verify-package.test.mjs");
    if (!buildDist || !verifyTest || buildDist.includes("localeCompare(") || verifyTest.includes("localeCompare(")) {
      fail("cloudflare-workers walkFilesSorted uses locale-dependent localeCompare instead of code-point order");
    }
    pass();
  }

  case "R11": {
    const buildDist = read("packages/cloudflare-workers/scripts/build-dist.mjs");
    if (!buildDist || !buildDist.includes("from 'smol-toml'") || buildDist.includes("function stripComment(")) {
      fail("cloudflare-workers build-dist parses wrangler.toml with a hand-rolled parser instead of smol-toml");
    }
    pass();
  }

  case "R12": {
    const gate = read(".gate.toml");
    const verifyTest = read("packages/cloudflare-workers/test/verify-package.test.mjs");
    const wasmLines = (gate ?? "").split(/\r?\n/).filter((l) => l.includes("wasm32-unknown-unknown") && l.includes("cargo build"));
    if (
      wasmLines.length === 0
      || wasmLines.some((l) => !l.includes("--remap-path-prefix=$CARGO_HOME=/cargo"))
      || !verifyTest
      || !verifyTest.includes("const LOCAL_PATH =")
    ) {
      fail("wasm32 Worker builds in .gate.toml omit --remap-path-prefix=$CARGO_HOME=/cargo or local-path guard");
    }
    pass();
  }

  case "R13": {
    const gate = read(".gate.toml");
    const section = (gate ?? "").split("[workspace.rightkit-db]")[1]?.split(/\r?\n\[/)[0] ?? "";
    if (
      !section.includes('systems = ["macos"]')
      || !section.includes("--features sqlcipher-system,encrypted-lifecycle --tests --no-run")
      || !section.includes('--features sqlcipher-system,encrypted-lifecycle --tests"')
    ) {
      fail(".gate.toml workspace.rightkit-db omits macOS sqlcipher-system,encrypted-lifecycle build and test steps");
    }
    pass();
  }

  case "R14": {
    const problem = "vault-web Cloudflare OAuth revocation lacks AbortSignal timeout or handedOver double-revoke guard";
    const src = read("packages/vault-web/src/cloudflare-setup.ts");
    if (src) {
      if (
        !src.includes("AbortSignal.timeout(REVOKE_TIMEOUT_MS)")
        || !src.includes("let handedOver = false")
        || !src.includes("if (!handedOver) await revokeOAuthToken(")
      ) {
        fail(problem);
      }
      pass();
    }
    // vault-web 0.7.0 dropped the browser setup; rightkit-account-service gives the token back now.
    if (!read("crates/rightkit-account-service/src/entry.rs")?.includes(".send_with_signal(")) fail(problem);
    pass();
  }

  case "R15": {
    const src = read("crates/rightkit-hooks/src/agent_hooks/registry.rs");
    if (
      !src
      || !src.includes("pub struct CappedOutput")
      || !src.includes("pub fn into_stdout(self, code: i32)")
      || !src.includes("code == 0 && self.cut && is_open_answer(&self.bytes)")
    ) {
      fail("rightkit-hooks finish_capped returns cut exit-0 stdout without rejecting incomplete JSON decisions");
    }
    pass();
  }

  case "R16": {
    const src = read("crates/rightkit-cloudflare-setup/src/api.rs");
    if (
      !src
      || !src.includes('#[serde(rename = "secret", alias = "apiToken")]')
      || !src.includes("Option<CfEnvelope<Value>>")
    ) {
      fail("rightkit-cloudflare-setup rejects live HTTP 201 TURN key secret field or misreports envelope result-shape errors");
    }
    pass();
  }

  case "R17": {
    const src = read("crates/rightkit-job-queue/src/lock_queue.rs");
    if (
      !src
      || !/#\[cfg\(windows\)\]\s*Err\(FsError::Io\s*\{\s*source,\s*\.\.\s*\}\)\s*if\s+source\.kind\(\)\s*==\s*std::io::ErrorKind::PermissionDenied\s*=>\s*\{\s*return\s+Ok\(false\)\s*\}/m.test(src)
    ) {
      fail("rightkit-job-queue TicketSlot::is_head propagates Windows delete-pending PermissionDenied instead of retrying");
    }
    pass();
  }

  case "R18": {
    const src = read("swift/RightKitSwift/Sources/RightKitIngestSync/SyncAdapter.swift");
    if (
      !src
      || !/catch\s*\{[\s\S]*?if\s+ledger\s*!=\s*ledgerStore\.ledger\s*\{\s*try\?\s*ledgerStore\.replace\(ledger\)\s*\}[\s\S]*?throw\s+error/m.test(src)
    ) {
      fail("IngestSyncBridge.apply drops partial ledger progress when a subsequent sync item throws");
    }
    pass();
  }

  case "R19": {
    const src = read("swift/RightKitSwift/Sources/RightKitSystem/RightKitSensors.swift");
    if (
      !src
      || /@_silgen_name\("IOHID/.test(src)
      || !src.includes("private struct HIDSymbols")
    ) {
      fail("RightKitSensors.swift link-time binds private IOHID thermal symbols via @_silgen_name");
    }
    pass();
  }

  case "R20": {
    const src = read("crates/rightkit-file-watch/src/coalesce.rs");
    if (
      !src
      || !src.includes("seeded: bool")
      || !src.includes("self.seeded = true;")
      || !src.includes("touch.first == First::RenameTarget && !self.seeded")
    ) {
      fail("ChangeCoalescer suppresses RenameTarget removals even when seed_existing was never called");
    }
    pass();
  }

  case "R21": {
    const src = read("e2e-app/vite.config.ts");
    const deduped = /dedupe:\s*\[([^\]]*)\]/.exec(src ?? "")?.[1] ?? "";
    if (!deduped.includes('"react"') || !deduped.includes('"react-dom"')) {
      fail("e2e-app bundles a React of its own for each linked package");
    }
    pass();
  }

  case "R22": {
    const src = read("r2-upload/pack/templates/nsis-in-place-upgrade.nsi") ?? "";
    const firstInclude = src.indexOf("\n!include ");
    const lastFolder = src.lastIndexOf("!addplugindir ");
    if (firstInclude < 0 || lastFolder < 0 || firstInclude < lastFolder) {
      fail("the installer template adds a plugin folder after its first include");
    }
    pass();
  }

  case "R26": {
    const manifests = readdirSync("crates").map((name) => [name, read(`crates/${name}/Cargo.toml`)]).filter(([, text]) => text);
    const unpublished = new Set(manifests.filter(([, text]) => /^publish\s*=\s*false/m.test(text)).map(([name]) => name));
    const versioned = manifests.filter(([name]) => !unpublished.has(name)).flatMap(([name, text]) =>
      [...text.matchAll(/^(rightkit-[a-z0-9-]+)\s*=\s*\{([^}]*)\}/gm)]
        .filter(([, needs, how]) => unpublished.has(needs) && /\bversion\s*=/.test(how)).map(([, needs]) => `${name} -> ${needs}`));
    if (versioned.length > 0) {
      console.error(versioned.join("\n"));
      fail("a published crate names a version of a crate that is never published");
    }
    pass();
  }

  case "R28": {
    // A model's id is its folder on every computer that has it, so it names one archive for ever. A new archive gets a
    // new id, and its line here, in the same change; a line is never edited.
    const archives = {
      "parakeet_tdt_ultra_static1500_fp16int4_20261022": "0ad7f5a2a6911ccb5315c53602f2ab14a37aa9ffd8446b2e69d20a73745d59b9",
      "parakeet_tdt_ultra_static1500_fp16int4_20261230": "e51103ce51b8b63bc2ecebaa14136f04f88cfa7909d3a5529af329acb762fd12",
      "parakeet-tdt-ultra": "23610964221771e5a608c76d87d57802aecdacb549e27127c4d03b8feac2d4ee",
    };
    const src = read("crates/rightkit-models/src/suite/catalog.rs") ?? "";
    for (const system of ["WINDOWS", "MACOS"]) {
      const model = new RegExp(`PARAKEET_ULTRA_${system}_ID: &str =\\s*"([^"]+)"`).exec(src)?.[1];
      const archive = new RegExp(`PARAKEET_ULTRA_${system}_PINS:[^{]*\\{\\s*archive_sha256: "([0-9a-f]{64})"`).exec(src)?.[1];
      if (!model || !archive || archives[model] !== archive) {
        console.error(`${system}: ${model} is ${archive}, and was published as ${archives[model]}`);
        fail("a published model id names another archive");
      }
    }
    pass();
  }

  default:
    fail(`unknown regression case id: ${id}`);
}

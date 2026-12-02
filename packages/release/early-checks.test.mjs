import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { COMPILE_TIER_IDS, RULES, BUILD_REFUSES, rulesForTier, runRules, tierOf } from "./app-check.mjs";
import {
  EARLY_CHECK_RULES, controlProtocolMismatch, controlServiceUnpinned, lintTableNotAdopted, noFakeData, ownerSessionReadOutsideOwner, preSealScriptMissing,
  qaRunnerPinMismatch, receiptInsideSnapshot, releaseConfigFacts, requirementAdmits, rightkitPinBehindFeed, signReceiptInSnapshot, versionAlreadySealed,
} from "./early-checks.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

function checkout(committed, extra = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-early-"));
  made.push(dir);
  for (const [rel, text] of [...Object.entries(committed), ...Object.entries(extra)]) {
    const file = path.join(dir, rel);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  }
  return { root: dir, repo: dir, files: Object.keys(committed), commit: "c".repeat(40) };
}

const config = ({ version = "1.2.3", qa = null, sign = "", app = "demo" } = {}) =>
  `const version = "${version}";\nexport default {\n  app: "${app}",\n  version,\n${qa ? `  qa: { version: "${qa}", config: "rightkit-qa.toml", journeys: { manifest: "journeys.toml", receipt: "qa/receipt.json" } },\n` : ""}${sign}};\n`;

test("releaseConfigFacts reads app, version (literal, const or shorthand), qa.version and signing receipts, and nothing nested", () => {
  const sign = `  targets: { win: { sign: { receipt: ".right-release/receipts/win.json", installerReceipt: path.join(a, "b") } }, mac: { notarize: { app: "x.app", receipt: "../state/n.json" } } },\n`;
  const facts = releaseConfigFacts("right-release.config.mjs", config({ qa: "0.10.17", sign }));
  assert.equal(facts.app, "demo");
  assert.equal(facts.version, "1.2.3");
  assert.equal(facts.qaVersion, "0.10.17");
  assert.deepEqual(facts.receipts, [
    { block: "sign", key: "receipt", value: ".right-release/receipts/win.json" },
    { block: "notarize", key: "receipt", value: "../state/n.json" },
  ], "the journeys receipt is not a signing receipt, and an expression is not a literal");
  const literal = releaseConfigFacts("right-release.config.mjs", "export default { app: 'p', version: '9.9.9', qa: { version: '1' } };");
  assert.equal(literal.version, "9.9.9");
  assert.equal(literal.qaVersion, "1");
  assert.equal(releaseConfigFacts("right-release.config.mjs", "export default { app: 'p', version: compute() };").version, undefined);
  assert.equal(releaseConfigFacts("right-release.config.mjs", "const x = 1;"), null);
  const json = releaseConfigFacts("right-release.config.json", JSON.stringify({ app: "j", version: "2.0.0", qa: { version: "0.10.1" }, targets: { win: { sign: { receipt: "r/a.json", installerReceipt: "../b.json" } } } }));
  assert.deepEqual([json.app, json.version, json.qaVersion, json.receipts.length], ["j", "2.0.0", "0.10.1", 2]);
  assert.equal(releaseConfigFacts("right-release.config.json", "{"), null);
});

const sealedManifest = (app, version, commit) => JSON.stringify({ schema: 1, releaseId: `${app}-${version}-${commit.slice(0, 8)}`, app, version, commit });

test("version-already-sealed: fails on a sealed set from another commit, naming version, commit and the bump", () => {
  const other = "a".repeat(40);
  const input = checkout({ "right-release.config.mjs": config() }, { [`.right-release/sealed/demo-1.2.3-${other.slice(0, 8)}/win/release-manifest.json`]: sealedManifest("demo", "1.2.3", other) });
  const found = versionAlreadySealed(input);
  assert.equal(found.length, 1);
  assert.match(found[0].problem, /demo version 1\.2\.3 is already sealed from commit a{40}/);
  assert.match(found[0].fix, /bump the version/);
  assert.equal(found[0].file, "right-release.config.mjs");
});

test("version-already-sealed: passes for the same commit, another version, another app; skips no config, no sealed folder, an unresolved version", () => {
  const same = "c".repeat(40);
  const sets = {
    [`.right-release/sealed/demo-1.2.3-${same.slice(0, 8)}/win/release-manifest.json`]: sealedManifest("demo", "1.2.3", same),
    ".right-release/sealed/demo-1.2.2-bbbbbbbb/win/release-manifest.json": sealedManifest("demo", "1.2.2", "b".repeat(40)),
    ".right-release/sealed/other-1.2.3-dddddddd/win/release-manifest.json": sealedManifest("other", "1.2.3", "d".repeat(40)),
    ".right-release/sealed/junk/win/release-manifest.json": "{",
  };
  assert.deepEqual(versionAlreadySealed(checkout({ "right-release.config.mjs": config() }, sets)), [], "the same commit reuses its set");
  assert.deepEqual(versionAlreadySealed(checkout({ "README.md": "x" }, sets)), [], "no release config: skipped");
  assert.deepEqual(versionAlreadySealed(checkout({ "right-release.config.mjs": config() })), [], "no sealed folder: skipped");
  const other = { ".right-release/sealed/demo-1.2.3-aaaaaaaa/win/release-manifest.json": sealedManifest("demo", "1.2.3", "a".repeat(40)) };
  assert.deepEqual(versionAlreadySealed(checkout({ "right-release.config.mjs": "export default { app: 'demo', version: compute() };" }, other)), [], "version is an expression: skipped");
});

test("receiptInsideSnapshot is build-release.mjs's predicate from the literal alone", () => {
  for (const inside of [".right-release/receipts/x.json", "receipts/x.json", "./x.json", "a/../x.json", "a\\b.json", "."]) assert.equal(receiptInsideSnapshot(inside), true, inside);
  for (const outside of ["../state/x.json", "..\\state\\x.json", "a/../../x.json", "/var/state/x.json", "C:\\state\\x.json", "", undefined]) assert.equal(receiptInsideSnapshot(outside), false, String(outside));
});

test("sign-receipt-in-snapshot: fails on sign.receipt, sign.installerReceipt and notarize.receipt inside the snapshot", () => {
  const sign = `  targets: { win: { sign: { receipt: "out/win.json", installerReceipt: "../ok.json" } }, mac: { notarize: { receipt: "mac/n.json" } } },\n`;
  const found = signReceiptInSnapshot(checkout({ "apps/x/right-release.config.mjs": config({ sign }) }));
  assert.deepEqual(found.map((f) => f.subject).sort(), ["notarize.receipt:mac/n.json", "sign.receipt:out/win.json"]);
  assert.match(found[0].problem, /inside the snapshot/);
});

test("sign-receipt-in-snapshot: passes outside the snapshot, an expression, the journeys receipt; skips an app with no receipts or no config", () => {
  const sign = `  targets: { win: { sign: { receipt: "../state/win.json", installerReceipt: path.join(state, "i.json") } } },\n`;
  assert.deepEqual(signReceiptInSnapshot(checkout({ "right-release.config.mjs": config({ qa: "0.10.17", sign }) })), []);
  assert.deepEqual(signReceiptInSnapshot(checkout({ "right-release.config.mjs": config() })), []);
  assert.deepEqual(signReceiptInSnapshot(checkout({ "README.md": "x" })), []);
  assert.deepEqual(signReceiptInSnapshot(checkout({ "right-release.config.json": JSON.stringify({ app: "j", version: "1.0.0", targets: { win: { sign: { receipt: "r.json" } } } }) })).map((f) => f.subject), ["sign.receipt:r.json"]);
});

test("requirementAdmits follows Cargo's comparators", () => {
  const yes = [["=0.10.17", "0.10.17"], ["0.10.17", "0.10.17"], ["0.10.17", "0.10.18"], ["^0.10", "0.10.17"], ["~0.10.1", "0.10.17"], ["0.10.*", "0.10.17"], ["*", "0.10.17"], [">=0.10, <0.11", "0.10.17"], ["=0.10.17, <1", "0.10.17"], ["1", "1.4.0"]];
  const no = [["=0.10.15", "0.10.17"], ["0.10.17", "0.10.16"], ["0.10.17", "0.11.0"], ["^0.0.3", "0.0.4"], ["~0.10.1", "0.11.0"], ["0.9.*", "0.10.17"], [">=0.11", "0.10.17"], ["<0.10.17", "0.10.17"], ["not a requirement", "0.10.17"], ["", "0.10.17"]];
  for (const [req, v] of yes) assert.equal(requirementAdmits(req, v), true, `${req} admits ${v}`);
  for (const [req, v] of no) assert.equal(requirementAdmits(req, v), false, `${req} admits ${v}`);
});

test("qa-runner-pin-mismatch: fails per manifest, naming both versions (CodeRight: 0.10.15 in the config, =0.10.17 in two crates)", () => {
  const input = checkout({
    "apps/t/right-release.config.mjs": config({ qa: "0.10.15" }),
    "apps/t/qa-e2e/Cargo.toml": '[package]\nname = "qa-e2e"\n[dev-dependencies]\nrightkit-qa = { version = "=0.10.17", default-features = false }\n',
    "apps/t/src-tauri/Cargo.toml": '[package]\nname = "app"\n[dependencies]\nrightkit-qa = { version = "=0.10.17", optional = true }\n',
  });
  const found = qaRunnerPinMismatch(input);
  assert.deepEqual(found.map((f) => f.file).sort(), ["apps/t/qa-e2e/Cargo.toml", "apps/t/src-tauri/Cargo.toml"]);
  for (const f of found) { assert.match(f.problem, /=0\.10\.17/); assert.match(f.problem, /0\.10\.15/); assert.match(f.problem, /right-release\.config\.mjs/); }
});

test("qa-runner-pin-mismatch: passes when every requirement admits qa.version (dependency, target and workspace tables)", () => {
  const input = checkout({
    "right-release.config.mjs": config({ qa: "0.10.18" }),
    "a/Cargo.toml": '[dependencies]\nrightkit-qa = "=0.10.18"\n',
    "b/Cargo.toml": '[target.\'cfg(windows)\'.dev-dependencies.rightkit-qa]\nversion = "0.10"\n',
    "Cargo.toml": '[workspace]\nmembers = ["a", "b"]\n[workspace.dependencies]\nrightkit-qa = { version = "=0.10.18" }\n',
  });
  assert.deepEqual(qaRunnerPinMismatch(input), []);
});

test("qa-runner-pin-mismatch: skips the legacy plan version, no qa block, no pins, path/workspace/git pins, unparsable manifests, manifests outside the config's folder", () => {
  const manifest = '[dependencies]\nrightkit-qa = "=0.10.17"\n';
  assert.deepEqual(qaRunnerPinMismatch(checkout({ "right-release.config.mjs": config({ qa: "1" }), "Cargo.toml": manifest })), [], "legacy plan version");
  assert.deepEqual(qaRunnerPinMismatch(checkout({ "right-release.config.mjs": config(), "Cargo.toml": manifest })), [], "no qa block");
  assert.deepEqual(qaRunnerPinMismatch(checkout({ "right-release.config.mjs": config({ qa: "0.10.15" }), "Cargo.toml": '[dependencies]\nserde = "1"\n' })), [], "no rightkit-qa pin");
  assert.deepEqual(qaRunnerPinMismatch(checkout({
    "right-release.config.mjs": config({ qa: "0.10.15" }),
    "a/Cargo.toml": '[dependencies]\nrightkit-qa = { path = "../qa" }\n',
    "b/Cargo.toml": '[dependencies]\nrightkit-qa = { workspace = true }\n',
    "c/Cargo.toml": '[dependencies.rightkit-qa]\ngit = "https://example.invalid/x"\n',
    "d/Cargo.toml": "[dependencies\nbroken",
    "node_modules/x/Cargo.toml": manifest,
    "tests/fixtures/f/Cargo.toml": manifest,
  })), [], "path, workspace, git, broken, node_modules and fixture manifests");
  assert.deepEqual(qaRunnerPinMismatch(checkout({ "apps/ios/right-release.config.mjs": config({ qa: "0.10.15" }), "apps/tauri/Cargo.toml": manifest })), [], "another app's manifest");
  assert.deepEqual(qaRunnerPinMismatch(checkout({ "Cargo.toml": manifest })), [], "no release config");
});

const SHIPPED = `version = 1
[lints.rust]
unused_must_use = "deny"
unsafe_code = "forbid"
[lints.clippy]
unwrap_used = "deny"
disallowed_methods = "deny"
[ffi.rust]
unsafe_op_in_unsafe_fn = "deny"
[clippy]
allow-unwrap-in-tests = true
[[clippy.disallowed-methods]]
path = "std::thread::sleep"
reason = "wait on a signal"
`;
const INSTALLED = { "node_modules/@rightkit/lint/rules/rust.toml": SHIPPED, "node_modules/@rightkit/lint/package.json": '{"name":"@rightkit/lint","version":"0.1.0"}' };
const WS = '[workspace]\nmembers = ["crates/*"]\n[workspace.lints.rust]\nunused_must_use = "deny"\nunsafe_code = "forbid"\n[workspace.lints.clippy]\nunwrap_used = "deny"\ndisallowed_methods = "deny"\n';
const CLIPPY = 'allow-unwrap-in-tests = true\ndisallowed-methods = [\n  { path = "std::thread::sleep", reason = "wait" },\n]\n';
const MEMBER = '[package]\nname = "a"\n[lints]\nworkspace = true\n';
const adopted = (over = {}) => ({
  "right-release.config.mjs": config(),
  "package.json": '{"devDependencies":{"@rightkit/lint":"0.1.0"}}',
  "Cargo.toml": WS,
  "clippy.toml": CLIPPY,
  "crates/a/Cargo.toml": MEMBER,
  ...over,
});
const without = (committed, key) => Object.fromEntries(Object.entries(committed).filter(([k]) => k !== key));
const lint = (committed, extra = INSTALLED, tier = "compile") => lintTableNotAdopted({ ...checkout(committed, extra), tier });

test("lint-table-not-adopted: passes an app that carries the shipped table (workspace table, opted-in members, clippy.toml)", () => {
  assert.deepEqual(lint(adopted()), []);
  assert.deepEqual(lint(adopted(), INSTALLED, "release"), []);
  assert.deepEqual(lint(adopted(), INSTALLED, null), []);
});

test("lint-table-not-adopted: skips an app with no Rust and a repository with no release config", () => {
  assert.deepEqual(lint({ "right-release.config.mjs": config(), "package.json": "{}" }), []);
  assert.deepEqual(lint({ "right-release.config.mjs": config(), "node_modules/x/Cargo.toml": WS, "vendor/y/Cargo.toml": WS }), [], "Cargo manifests in skipped trees are not Rust");
  assert.deepEqual(lint({ "Cargo.toml": WS }), [], "no release config: not an app");
});

test("lint-table-not-adopted: an app with Rust that does not declare @rightkit/lint is not adopted", () => {
  const found = lint(adopted({ "package.json": '{"devDependencies":{}}' }));
  assert.equal(found.length, 1);
  assert.equal(found[0].subject, "not-declared");
  assert.match(found[0].problem, /does not adopt the RightKit lint rule set/);
  assert.deepEqual(lint(without(adopted(), "package.json")).map((f) => f.subject), ["not-declared"], "no package.json at all");
  assert.deepEqual(lint(adopted({ "package.json": '{"devDependencies":{"@rightkit/lint":"0.1.0"}}' }), {}).map((f) => f.subject), ["not-installed"], "installing it does not count until it is installed");
});

test("lint-table-not-adopted: declared but not installed is reported as not adopted; the table is read from the installed package, found through parent folders", () => {
  const found = lint(adopted(), {});
  assert.equal(found.length, 1);
  assert.equal(found[0].subject, "not-installed");
  assert.match(found[0].problem, /declared but not installed/);
  const nested = { ...without(adopted(), "package.json"), "app/package.json": '{"dependencies":{"@rightkit/lint":"0.1.0"}}' };
  assert.deepEqual(lint(nested, INSTALLED), [], "installed at the repository root, declared in app/");
  assert.deepEqual(lint(nested, Object.fromEntries(Object.entries(INSTALLED).map(([k, v]) => [`app/${k}`, v]))), [], "installed beside the declaring package.json");
  assert.equal(lint(adopted(), { "node_modules/@rightkit/lint/rules/rust.toml": "version = 2\n" })[0].subject, "shipped-table-unreadable");
});

test("lint-table-not-adopted: a missing or looser table entry, a member that did not opt in, and a short clippy.toml are findings", () => {
  const missing = lint(adopted({ "Cargo.toml": WS.replace('unwrap_used = "deny"\n', "") }));
  assert.deepEqual(missing.map((f) => [f.file, f.subject]), [["Cargo.toml", "lint-missing"]]);
  assert.match(missing[0].problem, /clippy\.unwrap_used = "deny" is missing/);
  const loose = lint(adopted({ "Cargo.toml": WS.replace('unwrap_used = "deny"', 'unwrap_used = "warn"') }));
  assert.deepEqual(loose.map((f) => f.subject), ["lint-too-loose"]);
  assert.match(loose[0].problem, /is "warn", the rule set requires at least "deny"/);
  assert.equal(lint(adopted({ "Cargo.toml": WS.replace('unwrap_used = "deny"', 'unwrap_used = { level = "forbid" }') })).length, 0, "a stricter level in table form passes");
  const stricter = lint(adopted({ "crates/b/Cargo.toml": '[package]\nname = "b"\n' }));
  assert.deepEqual(stricter.map((f) => [f.file, f.subject]), [["crates/b/Cargo.toml", "member-not-opted-in"]]);
  assert.deepEqual(lint(adopted({ "crates/b/Cargo.toml": '[package]\nname = "b"\n[lints.clippy]\npanic = "deny"\n' })).map((f) => f.subject), ["member-own-table"]);
  const noKey = lint(adopted({ "clippy.toml": CLIPPY.replace("allow-unwrap-in-tests = true\n", "") }));
  assert.deepEqual(noKey.map((f) => [f.file, f.subject]), [["clippy.toml", "clippy-key"]]);
  const noMethod = lint(adopted({ "clippy.toml": "allow-unwrap-in-tests = true\ndisallowed-methods = []\n" }));
  assert.deepEqual(noMethod.map((f) => f.subject), ["clippy-banned-method"]);
  assert.match(noMethod[0].problem, /std::thread::sleep/);
  assert.deepEqual(lint(without(adopted(), "clippy.toml")).map((f) => f.subject), ["clippy-config-missing"]);
});

test("lint-table-not-adopted: owner and FFI crates keep their own table, as rightkit-lint.json declares them; an undeclared own table is refused", () => {
  const own = '[package]\nname = "o"\n[lints.rust]\nunused_must_use = "deny"\nunsafe_code = "forbid"\n[lints.clippy]\nunwrap_used = "deny"\n';
  const ffi = '[package]\nname = "f"\n[lints.rust]\nunused_must_use = "deny"\nunsafe_op_in_unsafe_fn = "deny"\n[lints.clippy]\nunwrap_used = "deny"\ndisallowed_methods = "deny"\n';
  const crates = { "crates/o/Cargo.toml": own, "crates/o/clippy.toml": "allow-unwrap-in-tests = true\n", "crates/f/Cargo.toml": ffi };
  const declared = { "rightkit-lint.json": JSON.stringify({ owners: { "crates/o": ["disallowed_methods"] }, ffi: ["crates/f"] }) };
  assert.deepEqual(lint(adopted({ ...crates, ...declared })), [], "owner drops only disallowed_methods; the FFI crate swaps unsafe_code for unsafe_op_in_unsafe_fn");
  assert.equal(lint(adopted({ ...crates })).filter((f) => f.subject === "member-own-table").length, 2, "not declared: refused");
  const dropsMore = own.replace('unwrap_used = "deny"\n', "");
  assert.deepEqual(lint(adopted({ ...crates, ...declared, "crates/o/Cargo.toml": dropsMore })).map((f) => f.subject), ["lint-missing"], "an owner owns only what it lists");
  const inherits = '[package]\nname = "f"\n[lints]\nworkspace = true\n';
  assert.deepEqual(lint(adopted({ ...crates, ...declared, "crates/f/Cargo.toml": inherits })).map((f) => f.subject), ["ffi-crate-inherits"]);
});

test("lint-table-not-adopted: `adopting` is tolerated at the compile tier only", () => {
  const input = adopted({ "Cargo.toml": WS.replace('unwrap_used = "deny"\n', ""), "rightkit-lint.json": '{"adopting":["unwrap_used"]}' });
  assert.deepEqual(lint(input, INSTALLED, "compile"), []);
  assert.deepEqual(lint(input, INSTALLED, "release").map((f) => f.subject), ["lint-missing"]);
  assert.deepEqual(lint(input, INSTALLED, null).map((f) => f.subject), ["lint-missing"]);
});

test("lint-table-not-adopted: a standalone crate carries its own [lints]; invalid TOML and a bad configuration are findings, not crashes", () => {
  const standalone = {
    "right-release.config.mjs": config(), "package.json": '{"devDependencies":{"@rightkit/lint":"0.1.0"}}', "clippy.toml": CLIPPY,
    "Cargo.toml": '[package]\nname = "s"\n[lints.rust]\nunused_must_use = "deny"\nunsafe_code = "forbid"\n[lints.clippy]\nunwrap_used = "deny"\ndisallowed_methods = "deny"\n',
  };
  assert.deepEqual(lint(standalone), []);
  assert.deepEqual(lint({ ...standalone, "Cargo.toml": standalone["Cargo.toml"].replace('unsafe_code = "forbid"\n', "") }).map((f) => f.subject), ["lint-missing"]);
  assert.deepEqual(lint(adopted({ "crates/a/Cargo.toml": "[package\n" })).map((f) => f.subject), ["unreadable"]);
  assert.deepEqual(lint(adopted({ "packages/release/rightkit-versions.json": "{}" })), [], "RightKit monorepo itself is skipped");
  assert.deepEqual(lint(adopted({ "rightkit-lint.json": '{"owners":{"crates/a":[]}}' })).map((f) => f.subject), ["config-unreadable"]);
  assert.deepEqual(lint(adopted({ "rightkit-lint.json": "{" })).map((f) => f.subject), ["config-unreadable"]);
});

test("rightkit-pin-behind-feed: flags stale @rightkit/* and rightkit-* pins, passes current, skips workspace/path/git and RightKit repo", () => {
  const feed = { registry: { npm: { "@rightkit/release": "0.6.95", "@rightkit/lint": "0.1.0" }, cargo: { "rightkit-daemon": "0.9.5" } } };
  const stale = checkout({
    "package.json": '{"devDependencies":{"@rightkit/release":"0.6.94","@rightkit/lint":"0.1.0"}}',
    "Cargo.toml": '[package]\nname="app"\n[dependencies]\nrightkit-daemon = "0.9.4"\n',
  });
  assert.deepEqual(rightkitPinBehindFeed({ ...stale, feed }).map((f) => f.subject).sort(), [
    "dependencies:rightkit-daemon",
    "devDependencies:@rightkit/release",
  ]);
  const ok = checkout({
    "package.json": '{"devDependencies":{"@rightkit/release":"0.6.95","@rightkit/lint":"^0.1.0"}}',
    "Cargo.toml": '[workspace]\n[workspace.dependencies]\nrightkit-daemon = "0.9.5"\n',
  });
  assert.deepEqual(rightkitPinBehindFeed({ ...ok, feed }), []);
  const skipped = checkout({
    "package.json": '{"dependencies":{"@rightkit/release":"workspace:*"}}',
    "crates/a/Cargo.toml": '[dependencies]\nrightkit-daemon = { path = "../daemon" }\n',
  });
  assert.deepEqual(rightkitPinBehindFeed({ ...skipped, feed }), []);
  const renamedFeed = { registry: { npm: {}, cargo: { "rightkit-memory": "0.3.1", "rightkit-memory-client": "0.1.2", "rightkit-daemon": "0.9.5" } } };
  const renamed = checkout({ "Cargo.toml": '[workspace]\n[workspace.dependencies]\nrightkit-memory = { package = "rightkit-memory-client", version = "=0.1.2" }\nhost-daemon = { package = "rightkit-daemon", version = "=0.9.4" }\n' });
  assert.deepEqual(rightkitPinBehindFeed({ ...renamed, feed: renamedFeed }).map((f) => f.subject), ["workspace.dependencies:rightkit-daemon"]);
  const rkRepo = checkout({
    "packages/release/rightkit-versions.json": JSON.stringify(feed),
    "package.json": '{"devDependencies":{"@rightkit/release":"0.1.0"}}',
  });
  assert.deepEqual(rightkitPinBehindFeed({ ...rkRepo, feed }), []);
});

test("preseal-script-missing: fails when literal preSeal script is missing, passes when committed, skips absent or non-literal", () => {
  const cfg = `export default {\n  app: "hr",\n  targets: { mac: { preSeal: { cmd: "node", args: ["scripts/assert-macos-ane-engine-identity.mjs"] } } },\n};\n`;
  const missing = checkout({ "tauri-app-next/right-release.config.mjs": cfg });
  assert.deepEqual(preSealScriptMissing(missing).map((f) => f.subject), ["preSeal:scripts/assert-macos-ane-engine-identity.mjs"]);
  const present = checkout({ "tauri-app-next/right-release.config.mjs": cfg, "tauri-app-next/scripts/assert-macos-ane-engine-identity.mjs": "// ok\n" });
  assert.deepEqual(preSealScriptMissing(present), []);
  assert.deepEqual(preSealScriptMissing(checkout({ "right-release.config.mjs": config() })), []);
});

test("the six rules are registered with their tiers; the two sealing refusals cannot be excused by a baseline", () => {
  const byId = new Map(RULES.map((rule) => [rule.id, rule]));
  const expected = {
    "version-already-sealed": "compile",
    "sign-receipt-in-snapshot": "compile",
    "qa-runner-pin-mismatch": "compile",
    "lint-table-not-adopted": "compile",
    "rightkit-pin-behind-feed": "compile",
    "preseal-script-missing": "compile",
    "no-fake-data": "compile",
    "control-service-unpinned": "compile",
    "owner-session-read-outside-owner": "compile",
  };
  for (const [id, tier] of Object.entries(expected)) {
    assert.ok(byId.has(id), `${id} is registered`);
    assert.equal(tierOf(byId.get(id)), tier, `${id} runs at the ${tier} tier`);
    assert.equal(rulesForTier("release").some((r) => r.id === id), true, `${id} runs at the release tier`);
    assert.equal(rulesForTier("compile").some((r) => r.id === id), tier === "compile", `${id} compile-tier membership`);
  }
  assert.deepEqual(EARLY_CHECK_RULES.map((r) => r.id).sort(), Object.keys(expected).sort());
  assert.equal(new Set(RULES.map((r) => r.id)).size, RULES.length, "rule ids are unique");
  assert.equal(COMPILE_TIER_IDS.has("qa-runner-pin-mismatch") && COMPILE_TIER_IDS.has("lint-table-not-adopted") && COMPILE_TIER_IDS.has("rightkit-pin-behind-feed") && COMPILE_TIER_IDS.has("preseal-script-missing"), true);
  assert.equal(BUILD_REFUSES.includes("version-already-sealed") && BUILD_REFUSES.includes("sign-receipt-in-snapshot"), true);
  for (const id of ["no-fake-data", "control-service-unpinned", "owner-session-read-outside-owner"]) assert.equal(BUILD_REFUSES.includes(id), true, `${id} cannot be excused by a baseline`);
});

const SHA_A = "a".repeat(64);
const PIN = {
  schema: 1, crate: "rightkit-control", sources: ["registry+https://github.com/rust-lang/crates.io-index"], minVersion: "0.4.0",
  versions: { "0.4.0": { checksum: SHA_A, protocol: 1 } }, runners: { "0.11.0": { protocol: 1 }, "0.12.0": { protocol: 2 } },
};
const lockOf = (version, { source = "registry+https://github.com/rust-lang/crates.io-index", checksum = SHA_A } = {}) =>
  `[[package]]\nname = "rightkit-control"\nversion = "${version}"\n${source ? `source = "${source}"\n` : ""}${checksum ? `checksum = "${checksum}"\n` : ""}`;

test("control-service-unpinned: only a pinned release from the registry passes; the old crate, a path copy and a changed checksum do not", () => {
  const run = (lock) => controlServiceUnpinned({ ...checkout({ "Cargo.lock": lock }), pin: PIN });
  assert.deepEqual(run(lockOf("0.4.0")), []);
  assert.deepEqual(run('[[package]]\nname = "serde"\nversion = "1.0.0"\n'), []);
  assert.match(run(lockOf("0.3.0"))[0].problem, /not a pinned release/);
  assert.match(run(lockOf("0.4.0", { source: null, checksum: null }))[0].problem, /path or git source/);
  assert.match(run(lockOf("0.4.0", { checksum: "b".repeat(64) }))[0].problem, /checksum/);
  assert.match(run(lockOf("0.4.0", { source: "registry+https://example.com/index" }))[0].problem, /its source is/);
});

test("control-service-unpinned: the RightKit tree is not an app and is skipped", () => {
  const input = checkout({ "Cargo.lock": lockOf("0.3.0"), "packages/release/package.json": '{ "name": "@rightkit/release" }' });
  assert.deepEqual(controlServiceUnpinned({ ...input, pin: PIN }), []);
});

test("qa-runner-pin-mismatch also compares the runner's control protocol with the rightkit-control the lock pins", () => {
  const input = (qa) => ({ ...checkout({ "right-release.config.mjs": config({ qa }), "Cargo.lock": lockOf("0.4.0") }), pin: PIN });
  assert.deepEqual(controlProtocolMismatch(input("0.11.0")), []);
  assert.match(controlProtocolMismatch(input("0.12.0"))[0].problem, /protocol 2.*protocol|speaks control protocol 2/);
  assert.match(controlProtocolMismatch(input("0.9.0"))[0].problem, /gives no protocol/);
  assert.deepEqual(controlProtocolMismatch({ ...checkout({ "right-release.config.mjs": config({ qa: "0.12.0" }), "Cargo.lock": lockOf("0.3.0") }), pin: PIN }), []);
});

test("no-fake-data: seeds, fixtures, mocks, redirects and data-root overrides in journey code and the QA config are refused", () => {
  const found = (committed) => noFakeData(checkout(committed)).map((f) => f.subject).sort();
  const journey = '[package]\nname = "demo-e2e"\n';
  assert.deepEqual(found({ "crates/demo-e2e/Cargo.toml": journey, "crates/demo-e2e/src/main.rs": "app.click(\"Save\")?;\nlet text = app.dom(\"h1\")?;" }), []);
  assert.deepEqual(found({ "crates/demo-e2e/Cargo.toml": journey, "crates/demo-e2e/src/main.rs": "seed_history(3);" }), ["crates/demo-e2e/src/main.rs#seed"]);
  assert.deepEqual(found({ "crates/demo-e2e/Cargo.toml": journey, "crates/demo-e2e/src/a.rs": "let s = MockServer::start();" }), ["crates/demo-e2e/src/a.rs#mock"]);
  assert.deepEqual(found({ "crates/demo-e2e/Cargo.toml": journey, "crates/demo-e2e/src/a.rs": "cmd.env(\"HOME\", tmp);" }), ["crates/demo-e2e/src/a.rs#environment-redirect"]);
  assert.deepEqual(found({ "crates/demo-e2e/Cargo.toml": journey, "crates/demo-e2e/src/a.rs": "cmd.env(\"RIGHTKIT_SUITE_ROOT\", tmp);" }), ["crates/demo-e2e/src/a.rs#data-root-override"]);
  assert.deepEqual(found({ "crates/demo-e2e/Cargo.toml": journey, "crates/demo-e2e/src/a.rs": "cmd.env(\"RIGHTKIT_QA_HIDDEN\", \"1\");" }), ["crates/demo-e2e/src/a.rs#data-root-override"]);
  assert.deepEqual(found({ "rightkit-qa.toml": '[snapshot]\napp_name = "demo"\ndata_root = "x"\n' }), ["rightkit-qa.toml#config-data-root"]);
  assert.deepEqual(found({ "journeys.toml": '[[journey]]\nid = "J-1"\ndata = "seeded"\n' }), ["journeys.toml#config-data-kind"]);
  assert.deepEqual(found({ "journeys.toml": '[[journey]]\nid = "J-1"\ndata = "real"\n' }), []);
  assert.deepEqual(found({ "src/lib.rs": "seed_history(3); MockServer::start();" }), []);
});

test("owner-session-read-outside-owner: an app naming an owner-session option is refused; the owning crates and the RightKit tree are not", () => {
  const names = 'const A: &str = "RIGHTKIT_QA_HIDDEN";';
  assert.deepEqual(ownerSessionReadOutsideOwner(checkout({ "src-tauri/src/main.rs": "fn main() {}" })), []);
  const bad = ownerSessionReadOutsideOwner(checkout({ "src-tauri/src/main.rs": `${names}\n` }));
  assert.deepEqual(bad.map((f) => f.subject), ["src-tauri/src/main.rs:1:RIGHTKIT_QA_HIDDEN"]);
  assert.deepEqual(ownerSessionReadOutsideOwner(checkout({ "crates/rightkit-control/Cargo.toml": '[package]\nname = "rightkit-control"\n', "crates/rightkit-control/src/session.rs": names })), []);
  assert.deepEqual(ownerSessionReadOutsideOwner(checkout({ "packages/release/package.json": '{ "name": "@rightkit/release" }', "src/a.rs": names })), []);
  assert.equal(ownerSessionReadOutsideOwner(checkout({ "a.rs": "RIGHTKIT_QA_HIDDEN_X" })).length, 0);
});

test("runRules hands the tier to every rule", () => {
  const seen = [];
  const rules = [{ id: "probe", gap: "T", run: ({ tier }) => { seen.push(tier); return []; } }];
  runRules({ root: ".", commit: "c", files: [], repo: ".", rules, tier: "compile" });
  runRules({ root: ".", commit: "c", files: [], repo: ".", rules });
  assert.deepEqual(seen, ["compile", null]);
});

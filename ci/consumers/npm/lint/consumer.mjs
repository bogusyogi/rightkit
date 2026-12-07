import { validateInstalledArtifact } from './provenance.mjs';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const recipeId = 'lint-rules-check-apply-bin-consumer';
const result = {
  schemaVersion: 1, recipeId, ok: false, nativeHostQualified: false,
  host: { platform: process.platform, arch: process.arch, node: process.version },
  artifact: null, scenarios: [], errors: [],
};
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };
// Fixture failures report fixed scenario names only: never serialize an untrusted fixture or CLI error.
let stage = 'artifact-provenance';
let scratch = null;

// The reviewed rule set, written out here on purpose: the recipe pins the data the package ships, it does not read the expectation from it.
const LINTS = {
  rust: { unused_must_use: 'deny', unsafe_code: 'forbid' },
  clippy: {
    allow_attributes: 'deny', let_underscore_must_use: 'deny', let_underscore_future: 'deny', unused_result_ok: 'deny',
    unwrap_used: 'deny', expect_used: 'deny', panic: 'deny', todo: 'deny', unimplemented: 'deny', dbg_macro: 'deny', disallowed_methods: 'deny',
  },
};
const FFI = { rust: { unsafe_op_in_unsafe_fn: 'deny' }, clippy: { undocumented_unsafe_blocks: 'deny' } };
const CLIPPY_KEYS = { 'allow-unwrap-in-tests': true, 'allow-expect-in-tests': true, 'allow-panic-in-tests': true, 'allow-dbg-in-tests': true };
const BANNED = [
  'std::thread::sleep', 'tokio::time::sleep', 'std::process::Command::new', 'tokio::process::Command::new',
  'std::fs::rename', 'std::fs::copy', 'std::fs::remove_dir_all', 'std::env::var', 'std::env::var_os', 'std::env::vars', 'std::env::vars_os',
  'tokio::fs::rename', 'tokio::fs::copy', 'tokio::fs::remove_dir_all', 'std::env::home_dir',
];
const MESSAGE_KEYS = [
  'allow_attributes', 'disallowed_methods', 'dbg_macro', 'expect_used', 'let_underscore_future', 'let_underscore_must_use', 'panic', 'todo',
  'undocumented_unsafe_blocks', 'unimplemented', 'unsafe_code', 'unsafe_op_in_unsafe_fn', 'unused_must_use', 'unused_result_ok', 'unwrap_used',
].sort();
const COMMENTS_EXPORTS = [
  'ALWAYS_OUTSIDE', 'BASELINE_PATH', 'BASELINE_RULE', 'LANGUAGE', 'REQUIRED', 'analyse', 'buildRules', 'check', 'codeOnly', 'commentsOf', 'count', 'gather',
  'groupOf', 'isOutside', 'languageOf', 'list', 'loadBaseline', 'renderBaseline', 'requiredBy', 'runComments', 'strip', 'stripText', 'tracked', 'verify',
];
const DOCS_EXPORTS = [
  'BASELINE_PATH', 'BASELINE_RULE', 'DEFAULT_GLOBS', 'MIN_BULLET_LENGTH', 'REF_EXTENSIONS', 'check', 'deadRefs', 'duplicateBullets', 'globToRegExp',
  'listRepoFiles', 'measure', 'normaliseBullet', 'proseFiles', 'proseLines', 'renderBaseline', 'report', 'runDocs', 'loadBaseline',
].sort();
const USAGE = 'usage: rightkit-lint check [--root <dir>] [--tier compile|release] [--json] | apply [--root <dir>] | rules | comments <check|list|strip|verify|count> [paths...] [--update] [--root <dir>] | docs <check|report> [--update] [--root <dir>] | admission [--root <dir>] [--json]\n';
const SUMMARY = /^rightkit-lint: (\d+) Cargo workspace\(s\); (\d+) finding\(s\), (\d+) refused at (compile|release)/;

try {
  const archive = required('RIGHTKIT_CONSUMER_ARTIFACT');
  assert(archive.startsWith('/') || /^[A-Za-z]:[\\/]/.test(archive), 'artifact must be absolute');
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/lint');
  const waiversUrl = import.meta.resolve('@rightkit/lint/waivers');
  const commentsUrl = import.meta.resolve('@rightkit/lint/comments');
  const docsUrl = import.meta.resolve('@rightkit/lint/docs');
  const provenance = validateInstalledArtifact({
    fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/lint', rootResolvedUrl: root,
    entries: { '@rightkit/lint': root, '@rightkit/lint/waivers': waiversUrl, '@rightkit/lint/comments': commentsUrl, '@rightkit/lint/docs': docsUrl },
  });
  result.artifact = provenance.artifact;
  const lint = await import(provenance.entries['@rightkit/lint']);
  const waivers = await import(provenance.entries['@rightkit/lint/waivers']);
  const comments = await import(provenance.entries['@rightkit/lint/comments']);
  const docs = await import(provenance.entries['@rightkit/lint/docs']);
  const packageRoot = realpathSync(path.resolve(path.dirname(realpathSync(fileURLToPath(root))), '..'));
  const installed = JSON.parse(readFileSync(path.join(packageRoot, 'package.json'), 'utf8'));
  const bin = path.join(packageRoot, 'bin', 'rightkit-lint.mjs');
  const run = async (name, body) => { stage = name; const evidence = await body(); result.scenarios.push({ name, ok: true, evidence }); };

  // Fixture workspaces are written to a private temp directory, never to the install, and are not git repositories.
  scratch = realpathSync(mkdtempSync(path.join(os.tmpdir(), 'rk-lint-consumer-')));
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('GIT_')));
  env.GIT_CEILING_DIRECTORIES = scratch;
  const write = (dir, files) => {
    for (const [relative, text] of Object.entries(files)) {
      const file = path.join(dir, ...relative.split('/'));
      mkdirSync(path.dirname(file), { recursive: true });
      writeFileSync(file, text);
    }
    return dir;
  };
  const cli = args => {
    const child = spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', windowsHide: true, timeout: 60_000, cwd: scratch, env });
    assert.equal(child.error, undefined, 'the installed bin starts');
    assert.equal(child.signal, null);
    return { code: child.status, stdout: child.stdout, stderr: child.stderr };
  };
  const checkJson = (dir, extra = []) => {
    const out = cli(['check', '--root', dir, '--json', ...extra]);
    assert.ok([0, 1].includes(out.code), `check exit ${out.code}: ${out.stderr}`);
    assert.equal(out.stderr, '');
    return { code: out.code, report: JSON.parse(out.stdout) };
  };
  const byFile = (a, b) => (a.file < b.file ? -1 : a.file > b.file ? 1 : 0);
  const sortedFindings = report => [...report.findings].sort(byFile);

  // Fixture builders: literal TOML built from the constants above.
  const lintTable = (prefix, entries) => Object.entries(entries).map(([group, set]) => `[${prefix}.${group}]\n${Object.entries(set).map(([name, level]) => `${name} = ${typeof level === 'string' ? JSON.stringify(level) : level.raw}`).join('\n')}\n`).join('\n');
  const without = (lints, group, ...names) => ({ ...lints, [group]: Object.fromEntries(Object.entries(lints[group]).filter(([name]) => !names.includes(name))) });
  const withEntry = (lints, group, name, level) => ({ ...lints, [group]: { ...lints[group], [name]: level } });
  const rootManifest = (lints = LINTS, members = ['crates/*']) => `[workspace]\nresolver = "2"\nmembers = [${members.map(m => JSON.stringify(m)).join(', ')}]\n\n${lintTable('workspace.lints', lints)}`;
  const member = (name, tail = '[lints]\nworkspace = true\n') => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n\n${tail}`;
  const clippyToml = ({ keys = CLIPPY_KEYS, banned = BANNED } = {}) => `${Object.entries(keys).map(([key, value]) => `${key} = ${value}`).join('\n')}\ndisallowed-methods = [\n${banned.map(method => `    { path = "${method}", reason = "a reason" },`).join('\n')}\n]\n`;
  const SOURCE = 'pub fn value() -> u8 {\n    1\n}\n';
  let counter = 0;
  const workspace = (o = {}) => write(path.join(scratch, `ws-${String(counter++).padStart(2, '0')}`), {
    'Cargo.toml': o.root ?? rootManifest(),
    ...(o.clippy === null ? {} : { 'clippy.toml': o.clippy ?? clippyToml() }),
    'crates/app/Cargo.toml': o.app ?? member('app'),
    'crates/app/src/lib.rs': o.appSource ?? SOURCE,
    'crates/engine/Cargo.toml': o.engine ?? member('engine'),
    'crates/engine/src/lib.rs': o.engineSource ?? SOURCE,
    ...(o.files ?? {}),
  });
  // smol-toml returns null-prototype tables: compare plain copies.
  const rules = JSON.parse(JSON.stringify(lint.loadRules()));
  const message = name => { assert.equal(typeof rules.messages[name], 'string'); assert.ok(rules.messages[name].length > 0); return rules.messages[name]; };
  const lintFinding = (kind, file, group, name, level, have) => ({ kind, file, workspace: '.', group, name, level, have, message: message(name), adopting: false });

  await run('installed-manifest-and-exact-export-surface', async () => {
    assert.equal(installed.name, '@rightkit/lint');
    assert.equal(installed.version, version);
    assert.equal(installed.type, 'module');
    assert.equal(installed.main, 'lib/rust.mjs');
    assert.deepEqual(installed.exports, { '.': './lib/rust.mjs', './waivers': './lib/waivers.mjs', './comments': './lib/comments.mjs', './docs': './lib/docs.mjs', './rules/rust.toml': './rules/rust.toml' });
    // The packer may or may not strip the leading "./" of a bin target; either spelling is the same file.
    assert.deepEqual(Object.fromEntries(Object.entries(installed.bin).map(([key, target]) => [key, target.replace(/^\.\//, '')])), { 'rightkit-lint': 'bin/rightkit-lint.mjs' });
    assert.deepEqual(installed.dependencies, { 'smol-toml': '1.9.1' });
    for (const field of ['optionalDependencies', 'peerDependencies']) assert.equal(installed[field], undefined);
    assert.deepEqual(installed.rightkit.publishCheck.binSmoke, { 'rightkit-lint': { args: [], exitCode: 64, output: 'usage: rightkit-lint' } });
    assert.ok(readFileSync(bin, 'utf8').startsWith('#!/usr/bin/env node'));
    for (const shipped of ['bin/rightkit-lint.mjs', 'lib/rust.mjs', 'lib/waivers.mjs', 'lib/comments.mjs', 'lib/docs.mjs', 'lib/cli-error.mjs', 'lib/admission.mjs', 'rules/rust.toml', 'README.md', 'CHANGELOG.md']) assert.ok(existsSync(path.join(packageRoot, shipped)), shipped);
    // The `./rules/rust.toml` export is the installed rule file, byte for byte what loadRules reads.
    assert.equal(realpathSync(fileURLToPath(import.meta.resolve('@rightkit/lint/rules/rust.toml'))), realpathSync(path.join(packageRoot, 'rules', 'rust.toml')));
    assert.deepEqual(Object.keys(lint).sort(), ['apply', 'check', 'discover', 'loadConfig', 'loadRules']);
    for (const name of Object.keys(lint)) assert.equal(typeof lint[name], 'function', name);
    assert.deepEqual(Object.keys(waivers).sort(), ['WAIVER_REASONS', 'maskRust', 'maskTomlComments', 'waiverKindOf', 'waiversIn']);
    assert.deepEqual(Object.keys(comments).sort(), COMMENTS_EXPORTS);
    assert.deepEqual(Object.keys(docs).sort(), DOCS_EXPORTS);
    return { exports: ['.', './waivers', './comments', './docs', './rules/rust.toml'], bin: 'rightkit-lint', dependencies: 1, moduleExports: 5, waiverExports: 5, commentsExports: COMMENTS_EXPORTS.length, docsExports: DOCS_EXPORTS.length };
  });

  await run('rule-set-data-and-rules-command', async () => {
    assert.equal(rules.version, 1);
    assert.deepEqual(Object.keys(rules).sort(), ['bannedMethods', 'clippyKeys', 'ffi', 'lints', 'messages', 'version']);
    assert.deepEqual(rules.lints.rust, LINTS.rust);
    assert.deepEqual(rules.lints.clippy, LINTS.clippy);
    assert.deepEqual(rules.ffi.rust, FFI.rust);
    assert.deepEqual(rules.ffi.clippy, FFI.clippy);
    assert.deepEqual(rules.ffi, FFI);
    assert.equal(rules.lints.clippy.allow_attributes, 'deny');
    assert.equal(rules.lints.rust.unsafe_code, 'forbid');
    assert.deepEqual(rules.clippyKeys, CLIPPY_KEYS);
    assert.deepEqual(rules.bannedMethods.map(method => method.path), BANNED);
    for (const method of rules.bannedMethods) assert.ok(typeof method.reason === 'string' && method.reason.length > 0, method.path);
    assert.deepEqual(Object.keys(rules.messages).sort(), MESSAGE_KEYS);
    for (const [name, text] of Object.entries(rules.messages)) assert.ok(typeof text === 'string' && text.length > 0, name);
    // Every entry a workspace must carry has a message for the agent that trips it.
    for (const set of [...Object.values(rules.lints), ...Object.values(rules.ffi)]) for (const name of Object.keys(set)) assert.ok(rules.messages[name], name);
    // The bin prints the same data and exits 0.
    const printed = cli(['rules']);
    assert.equal(printed.code, 0);
    assert.equal(printed.stderr, '');
    assert.ok(printed.stdout.endsWith('\n'));
    assert.deepEqual(JSON.parse(printed.stdout), rules);
    // A rule file with another version is refused by name.
    const other = path.join(scratch, 'other-rules.toml');
    writeFileSync(other, 'version = 2\n');
    assert.throws(() => lint.loadRules(other), /unsupported rule set version 2/);
    return { version: 1, groups: 8, lintEntries: 13, ffiEntries: 2, clippyKeys: 4, bannedMethods: BANNED.length, messages: MESSAGE_KEYS.length };
  });

  await run('waiver-scanner-kinds-masking-and-reasons', async () => {
    const kinds = { 'src/lib.rs': 'rust', 'Cargo.toml': 'manifest', 'crates/x/Cargo.toml': 'manifest', '.cargo/config.toml': 'config', '.cargo/config': 'config', 'crates/x/.cargo/config.toml': 'config', 'tests/fixtures/waiver.rs': null, 'crates/x/tests/fixtures/Cargo.toml': null, 'README.md': null, 'src/lib.rs.bak': null };
    for (const [file, kind] of Object.entries(kinds)) assert.equal(waivers.waiverKindOf(file), kind, file);
    const reasons = waivers.WAIVER_REASONS;
    const rust = waivers.waiversIn([
      '#[allow(dead_code)]', '#![expect(unused)]', '#[cfg_attr(test, allow(unused))]', '#[warn(unused)]',
      '// #[allow(in_a_comment)]', '/* #[allow(in_a_block)] /* nested #[allow(x)] */ */', 'const S: &str = "#[allow(in_a_string)]";',
      'const R: &str = r#"#[allow(in_a_raw_string)]"#;', "const C: char = '[';", '#[cfg_attr(test, derive(Debug))]', '#[derive(Debug)]',
    ].join('\n'), 'rust');
    assert.deepEqual(rust, [{ line: 1, reason: reasons.attribute }, { line: 2, reason: reasons.attribute }, { line: 3, reason: reasons.cfgAttr }]);
    const manifest = waivers.waiversIn('[workspace.lints.clippy]\nunwrap_used = "deny"\ntodo = "allow" # comment\ndbg_macro = { level = "allow", priority = 1 }\n# panic = "allow"\n[lints]\nworkspace = true\n[package.metadata]\nnote = "allow"\n', 'manifest');
    assert.deepEqual(manifest, [{ line: 3, reason: `${reasons.level} at workspace.lints.clippy.todo` }, { line: 4, reason: `${reasons.level} at workspace.lints.clippy.dbg_macro` }]);
    const flags = waivers.waiversIn('[build]\nrustflags = ["-D", "warnings"]\n', 'config');
    assert.deepEqual(flags, []);
    assert.deepEqual(waivers.waiversIn('[build]\nrustflags = ["--cap-lints", "allow"]\n[target.x]\nrustflags = ["-A unused"]\n', 'config'), [{ line: 2, reason: reasons.flag }, { line: 4, reason: reasons.flag }]);
    assert.deepEqual(waivers.waiversIn('#[allow(x)]\n', null), []);
    return { fileKinds: 10, rustWaivers: 3, rustIgnored: 8, manifestWaivers: 2, rustflagWaivers: 2 };
  });

  await run('cli-usage-and-exit-64', async () => {
    const usage = cli([]);
    assert.equal(usage.code, 64);
    assert.equal(usage.stdout, '');
    assert.equal(usage.stderr, USAGE);
    assert.ok(usage.stderr.startsWith('usage: rightkit-lint'));
    for (const args of [['unknown'], ['check', '--tier', 'bogus'], ['check', '--tier'], ['check', '--nope'], ['rules', 'extra'], ['apply', '--json', '--bogus'], ['comments'], ['comments', 'count', '--nope']]) {
      const refused = cli(args);
      assert.equal(refused.code, 64, args.join(' '));
      assert.equal(refused.stdout, '');
      assert.ok(refused.stderr.startsWith('usage: rightkit-lint'), args.join(' '));
    }
    for (const [args, line] of [[['comments', 'bogus'], 'unknown comments command: bogus'], [['docs', 'bogus'], 'unknown docs command: bogus'], [['comments', 'strip'], 'strip needs at least one path; it never runs on the whole repository']]) {
      const refused = cli(args);
      assert.equal(refused.code, 64, args.join(' '));
      assert.equal(refused.stdout, '');
      assert.equal(refused.stderr, `${line}\n`, args.join(' '));
    }
    return { usage: 64, refusedArguments: 8, namedRefusals: 3 };
  });

  await run('fixtures-are-not-git-repositories', async () => {
    // `check` lists files with `git ls-files` and falls back to a directory walk when that fails. These fixtures are not git
    // repositories (and git cannot find a parent repository above the scratch directory), so the walk is what the scenarios exercise.
    const dir = workspace();
    const probe = spawnSync('git', ['-C', dir, 'rev-parse', '--git-dir'], { encoding: 'utf8', windowsHide: true, timeout: 30_000, env });
    assert.notEqual(probe.status, 0, 'the fixture is not inside a git repository');
    assert.equal(existsSync(path.join(dir, '.git')), false);
    return { gitRepository: false, discovery: 'directory-walk' };
  });

  await run('compliant-workspace-passes-and-json-shape', async () => {
    const dir = workspace();
    const human = cli(['check', '--root', dir]);
    assert.equal(human.code, 0, human.stdout);
    assert.equal(human.stderr, '');
    assert.equal(human.stdout, 'rightkit-lint: 1 Cargo workspace(s); 0 finding(s), 0 refused at compile\n');
    for (const tier of ['compile', 'release']) {
      const json = cli(['check', '--root', dir, '--tier', tier, '--json']);
      assert.equal(json.code, 0, tier);
      assert.equal(json.stderr, '');
      assert.ok(json.stdout.endsWith('\n'));
      const report = JSON.parse(json.stdout);
      assert.deepEqual(Object.keys(report).sort(), ['findings', 'refused', 'rulesVersion', 'tier', 'workspaces']);
      assert.deepEqual(report, { rulesVersion: 1, tier, workspaces: [{ kind: 'workspace', dir: '.', members: 2 }], findings: [], refused: 0 });
    }
    // The default root is the working directory.
    const here = spawnSync(process.execPath, [bin, 'check'], { encoding: 'utf8', windowsHide: true, timeout: 60_000, cwd: dir, env });
    assert.equal(here.status, 0, here.stdout);
    assert.match(here.stdout, SUMMARY);
    // The library says the same as the bin.
    assert.deepEqual(lint.check(dir), { workspaces: [{ kind: 'workspace', dir: '.', members: 2 }], findings: [] });
    return { workspaces: 1, members: 2, findings: 0, exit: 0, tiers: 2 };
  });

  await run('stricter-and-alternate-forms-pass', async () => {
    // An app may be stricter, never looser: forbid beats deny, inline tables carry a level, extra entries and keys are fine,
    // a `.clippy.toml` is read like `clippy.toml`, and a banned method may be a plain string.
    const stricter = withEntry(withEntry(withEntry(LINTS, 'clippy', 'panic', 'forbid'), 'clippy', 'expect_used', { raw: '{ level = "deny", priority = 1 }' }), 'clippy', 'unwrap_used', { raw: '{ level = "forbid" }' });
    const root = `${rootManifest({ ...stricter, rust: { ...stricter.rust, missing_docs: 'warn' } })}\n[workspace.lints.rustdoc]\nbroken_intra_doc_links = "deny"\n`;
    const clippy = `msrv = "1.80"\n${Object.entries(CLIPPY_KEYS).map(([key, value]) => `${key} = ${value}`).join('\n')}\ndisallowed-methods = [\n${BANNED.map((method, index) => (index % 2 === 0 ? `    "${method}",` : `    { path = "${method}" },`)).join('\n')}\n]\n`;
    const dir = workspace({ root, clippy: null, files: { '.clippy.toml': clippy } });
    const { code, report } = checkJson(dir);
    assert.deepEqual(report.findings, []);
    assert.equal(code, 0);
    return { forbidAboveDeny: true, inlineTableLevels: 2, extraEntriesAllowed: true, dotClippyToml: true, plainStringMethods: 6 };
  });

  await run('lint-table-findings', async () => {
    // A lint entry missing from the workspace table.
    const missing = checkJson(workspace({ root: rootManifest(without(LINTS, 'clippy', 'todo')) }));
    assert.equal(missing.code, 1);
    assert.deepEqual(missing.report.findings, [lintFinding('lint-missing', 'Cargo.toml', 'clippy', 'todo', 'deny', null)]);
    assert.equal(missing.report.refused, 1);
    const human = cli(['check', '--root', workspace({ root: rootManifest(without(LINTS, 'clippy', 'todo')) })]);
    assert.equal(human.code, 1);
    assert.equal(human.stdout, `Cargo.toml: missing clippy::todo = "deny"\n    ${message('todo')}\nrightkit-lint: 1 Cargo workspace(s); 1 finding(s), 1 refused at compile: {"lint-missing":1}\n`);
    // A rust-group entry missing and a whole group missing.
    const rustMissing = checkJson(workspace({ root: rootManifest(without(LINTS, 'rust', 'unsafe_code')) }));
    assert.deepEqual(rustMissing.report.findings, [lintFinding('lint-missing', 'Cargo.toml', 'rust', 'unsafe_code', 'forbid', null)]);
    const noClippyGroup = checkJson(workspace({ root: rootManifest({ rust: LINTS.rust, clippy: {} }) }));
    assert.deepEqual(noClippyGroup.report.findings.map(f => f.name).sort(), Object.keys(LINTS.clippy).sort());
    assert.ok(noClippyGroup.report.findings.every(f => f.kind === 'lint-missing' && f.group === 'clippy' && f.have === null));
    // Looser levels: warn for deny, deny for forbid, and an inline table's level counts.
    const loose = checkJson(workspace({ root: rootManifest(withEntry(withEntry(withEntry(LINTS, 'clippy', 'unwrap_used', 'warn'), 'rust', 'unsafe_code', 'deny'), 'rust', 'unused_must_use', { raw: '{ level = "warn" }' })) }));
    assert.equal(loose.code, 1);
    assert.deepEqual([...loose.report.findings].sort((a, b) => (a.name < b.name ? -1 : 1)), [
      lintFinding('lint-too-loose', 'Cargo.toml', 'rust', 'unsafe_code', 'forbid', 'deny'),
      lintFinding('lint-too-loose', 'Cargo.toml', 'rust', 'unused_must_use', 'deny', 'warn'),
      lintFinding('lint-too-loose', 'Cargo.toml', 'clippy', 'unwrap_used', 'deny', 'warn'),
    ]);
    const looseHuman = cli(['check', '--root', workspace({ root: rootManifest(withEntry(LINTS, 'clippy', 'unwrap_used', 'warn')) })]);
    assert.ok(looseHuman.stdout.startsWith('Cargo.toml: clippy::unwrap_used is "warn", needs "deny"\n'), looseHuman.stdout);
    // A member that did not opt in, and a member with its own table that the app did not declare.
    const notOptedIn = checkJson(workspace({ app: member('app', '') }));
    assert.equal(notOptedIn.code, 1);
    assert.equal(notOptedIn.report.findings.length, 1);
    const [optIn] = notOptedIn.report.findings;
    assert.deepEqual({ ...optIn, message: null }, { kind: 'member-not-opted-in', file: 'crates/app/Cargo.toml', workspace: '.', entry: 'crates/app', message: null, adopting: false });
    assert.match(optIn.message, /workspace = true/);
    const ownTable = checkJson(workspace({ app: member('app', '[lints.clippy]\nunwrap_used = "deny"\n') }));
    assert.equal(ownTable.code, 1);
    assert.deepEqual(ownTable.report.findings.map(f => [f.kind, f.file, f.entry]), [['member-own-table', 'crates/app/Cargo.toml', 'crates/app']]);
    // `workspace = false` is not an opt-in either.
    const optedOut = checkJson(workspace({ engine: member('engine', '[lints]\nworkspace = false\n') }));
    assert.deepEqual(optedOut.report.findings.map(f => [f.kind, f.file]), [['member-own-table', 'crates/engine/Cargo.toml']]);
    return { missing: 3, tooLoose: 3, memberNotOptedIn: 1, memberOwnTable: 2, exit: 1 };
  });

  await run('clippy-config-findings', async () => {
    // No clippy.toml at all: one finding for the workspace, not one per member.
    const none = checkJson(workspace({ clippy: null }));
    assert.equal(none.code, 1);
    assert.deepEqual(none.report.findings, [{ kind: 'clippy-config-missing', entry: 'clippy.toml', file: 'clippy.toml', workspace: '.', message: null, adopting: false }]);
    assert.equal(cli(['check', '--root', workspace({ clippy: null })]).stdout.split('\n')[0], 'clippy.toml: no clippy.toml');
    // A missing key, a key with the wrong value, and a missing banned method.
    const keys = { 'allow-unwrap-in-tests': true, 'allow-expect-in-tests': true, 'allow-dbg-in-tests': false };
    const broken = checkJson(workspace({ clippy: clippyToml({ keys, banned: BANNED.filter(method => method !== 'std::env::var') }) }));
    assert.equal(broken.code, 1);
    const reasonOf = method => rules.bannedMethods.find(entry => entry.path === method).reason;
    assert.deepEqual(broken.report.findings, [
      { kind: 'clippy-key', entry: 'allow-panic-in-tests', want: true, have: null, file: 'clippy.toml', workspace: '.', message: null, adopting: false },
      { kind: 'clippy-key', entry: 'allow-dbg-in-tests', want: true, have: false, file: 'clippy.toml', workspace: '.', message: null, adopting: false },
      { kind: 'clippy-banned-method', entry: 'std::env::var', reason: reasonOf('std::env::var'), file: 'clippy.toml', workspace: '.', message: null, adopting: false },
    ]);
    // Every banned method is required, one finding each.
    const empty = checkJson(workspace({ clippy: clippyToml({ banned: [] }) }));
    assert.deepEqual(empty.report.findings.map(f => f.entry), BANNED);
    assert.ok(empty.report.findings.every(f => f.kind === 'clippy-banned-method'));
    // A crate's own clippy.toml replaces the root one, so it must be complete too.
    const own = checkJson(workspace({ files: { 'crates/engine/clippy.toml': clippyToml({ banned: BANNED.slice(1) }) } }));
    assert.deepEqual(own.report.findings.map(f => [f.kind, f.entry, f.file]), [['clippy-banned-method', 'std::thread::sleep', 'crates/engine/clippy.toml']]);
    return { missingFile: 1, keyFindings: 2, bannedMethodFindings: 1, allBannedRequired: BANNED.length, ownFileJudged: true };
  });

  await run('waiver-findings-in-source-manifests-and-config', async () => {
    const appSource = '// #[allow(in_a_comment)]\n#[allow(dead_code)]\nfn unused() {}\n';
    const engineSource = '#![cfg_attr(test, allow(unused))]\npub fn value() -> u8 {\n    1\n}\n';
    const dir = workspace({
      appSource, engineSource,
      files: { 'crates/app/tests/fixtures/waiver.rs': '#[allow(unused)]\nfn fixture() {}\n', 'target/debug/build.rs': '#[allow(unused)]\nfn built() {}\n', 'node_modules/dep/lib.rs': '#[allow(unused)]\nfn dep() {}\n' },
    });
    const { code, report } = checkJson(dir);
    assert.equal(code, 1);
    const waiver = (file, line, reason) => ({ kind: 'waiver', file, line, entry: 'allow_attributes', message: `${reason}. ${message('allow_attributes')}`, adopting: false });
    assert.deepEqual(sortedFindings(report), [
      waiver('crates/app/src/lib.rs', 2, 'lint waiver attribute (allow/expect)'),
      waiver('crates/engine/src/lib.rs', 1, 'cfg_attr applies a lint waiver (allow/expect)'),
    ]);
    const human = cli(['check', '--root', dir]).stdout;
    assert.ok(human.includes(`crates/app/src/lib.rs:2: lint waiver\n    lint waiver attribute (allow/expect). ${message('allow_attributes')}\n`), human);
    // A lint level of allow in a manifest is both too loose and a waiver; a lint-disabling rustflag is a waiver.
    const root = rootManifest(withEntry(LINTS, 'clippy', 'dbg_macro', 'allow'));
    const line = root.split('\n').findIndex(text => text.startsWith('dbg_macro')) + 1;
    const manifest = checkJson(workspace({ root, files: { '.cargo/config.toml': '[build]\nrustflags = ["--cap-lints", "allow"]\n' } }));
    assert.equal(manifest.code, 1);
    assert.deepEqual(sortedFindings(manifest.report), [
      waiver('.cargo/config.toml', 2, 'rustflags disable lints (-A, --allow or --cap-lints)'),
      lintFinding('lint-too-loose', 'Cargo.toml', 'clippy', 'dbg_macro', 'deny', 'allow'),
      waiver('Cargo.toml', line, 'lint level set to allow at workspace.lints.clippy.dbg_macro'),
    ].sort(byFile));
    return { sourceWaivers: 1, cfgAttrWaivers: 1, commentIgnored: true, fixtureTreeSkipped: true, buildAndVendorSkipped: true, manifestLevelWaiver: 1, rustflagWaiver: 1 };
  });

  await run('adopting-reported-at-compile-refused-at-release', async () => {
    const adopting = { 'rightkit-lint.json': JSON.stringify({ adopting: ['unwrap_used'] }) };
    const root = rootManifest(without(LINTS, 'clippy', 'unwrap_used'));
    const dir = workspace({ root, files: adopting });
    const compile = cli(['check', '--root', dir]);
    assert.equal(compile.code, 0, compile.stdout);
    assert.equal(compile.stdout, `Cargo.toml: missing clippy::unwrap_used = "deny" [adopting]\n    ${message('unwrap_used')}\nrightkit-lint: 1 Cargo workspace(s); 1 finding(s), 0 refused at compile: {"lint-missing":1}\n`);
    const release = cli(['check', '--root', dir, '--tier', 'release']);
    assert.equal(release.code, 1);
    assert.match(release.stdout, /\[adopting\]/);
    assert.match(release.stdout, /1 finding\(s\), 1 refused at release: \{"lint-missing":1\}\n$/);
    const json = checkJson(dir);
    assert.equal(json.code, 0);
    assert.deepEqual(json.report.findings, [{ ...lintFinding('lint-missing', 'Cargo.toml', 'clippy', 'unwrap_used', 'deny', null), adopting: true }]);
    assert.equal(json.report.refused, 0);
    const jsonRelease = checkJson(dir, ['--tier', 'release']);
    assert.deepEqual([jsonRelease.code, jsonRelease.report.tier, jsonRelease.report.refused, jsonRelease.report.findings[0].adopting], [1, 'release', 1, true]);
    // An adopting entry excuses only itself.
    const two = checkJson(workspace({ root: rootManifest(without(LINTS, 'clippy', 'unwrap_used', 'todo')), files: adopting }));
    assert.equal(two.code, 1);
    assert.deepEqual(two.report.findings.map(f => [f.name, f.adopting]).sort(), [['todo', false], ['unwrap_used', true]]);
    assert.equal(two.report.refused, 1);
    // The same declaration in package.json under "rightkitLint" is read when there is no rightkit-lint.json.
    const viaPackage = workspace({ root, files: { 'package.json': JSON.stringify({ name: 'app', private: true, rightkitLint: { adopting: ['unwrap_used'] } }) } });
    assert.equal(cli(['check', '--root', viaPackage]).code, 0);
    assert.equal(cli(['check', '--root', viaPackage, '--tier', 'release']).code, 1);
    return { compile: 0, release: 1, jsonAdoptingFlag: true, excusesOnlyItself: true, packageJsonKey: true };
  });

  const ownerCrate = ({ drop = [], clippy = null } = {}) => {
    let lints = LINTS;
    for (const name of drop) lints = without(lints, 'clippy', name);
    return { files: { 'crates/wait/Cargo.toml': member('wait', lintTable('lints', lints)), 'crates/wait/src/lib.rs': SOURCE, ...(clippy === null ? {} : { 'crates/wait/clippy.toml': clippy }) } };
  };
  const owners = (crate, entries) => ({ 'rightkit-lint.json': JSON.stringify({ owners: { [crate]: entries } }) });

  await run('owner-crate-drops-only-its-declared-entry', async () => {
    // The owner keeps its own table and its own clippy.toml, and may drop disallowed_methods and the banned methods it owns.
    const own = ownerCrate({ drop: ['disallowed_methods'], clippy: clippyToml({ banned: [] }) });
    const ok = checkJson(workspace({ files: { ...own.files, ...owners('crates/wait', ['disallowed_methods']) } }));
    assert.deepEqual(ok.report.findings, []);
    assert.equal(ok.code, 0);
    // It may not drop anything else from its table ...
    const another = ownerCrate({ drop: ['disallowed_methods', 'unwrap_used'], clippy: clippyToml({ banned: [] }) });
    const droppedLint = checkJson(workspace({ files: { ...another.files, ...owners('crates/wait', ['disallowed_methods']) } }));
    assert.equal(droppedLint.code, 1);
    assert.deepEqual(droppedLint.report.findings, [{ ...lintFinding('lint-missing', 'crates/wait/Cargo.toml', 'clippy', 'unwrap_used', 'deny', null) }]);
    // ... nor a clippy.toml key.
    const keyless = ownerCrate({ drop: ['disallowed_methods'], clippy: clippyToml({ keys: { 'allow-unwrap-in-tests': true, 'allow-expect-in-tests': true, 'allow-dbg-in-tests': true }, banned: [] }) });
    const droppedKey = checkJson(workspace({ files: { ...keyless.files, ...owners('crates/wait', ['disallowed_methods']) } }));
    assert.deepEqual(droppedKey.report.findings, [{ kind: 'clippy-key', entry: 'allow-panic-in-tests', want: true, have: null, file: 'crates/wait/clippy.toml', workspace: '.', message: null, adopting: false }]);
    // An owner of another entry keeps every banned method in its own clippy.toml.
    const partial = ownerCrate({ drop: ['unwrap_used'], clippy: clippyToml({ banned: BANNED.filter(method => method !== 'std::fs::copy') }) });
    const droppedMethod = checkJson(workspace({ files: { ...partial.files, ...owners('crates/wait', ['unwrap_used']) } }));
    assert.deepEqual(droppedMethod.report.findings.map(f => [f.kind, f.entry, f.file]), [['clippy-banned-method', 'std::fs::copy', 'crates/wait/clippy.toml']]);
    // A crate that is not declared cannot keep its own table, even a complete one.
    const undeclared = checkJson(workspace({ files: ownerCrate().files }));
    assert.equal(undeclared.code, 1);
    assert.deepEqual(undeclared.report.findings.map(f => [f.kind, f.file, f.entry]), [['member-own-table', 'crates/wait/Cargo.toml', 'crates/wait']]);
    // An owner declaration with no entries is a configuration error.
    const empty = cli(['check', '--root', workspace({ files: owners('crates/wait', []) })]);
    assert.equal(empty.code, 2);
    assert.equal(empty.stdout, '');
    assert.match(empty.stderr, /^rightkit-lint: .*owners\["crates\/wait"\] must list the entries that crate owns\n$/);
    return { ownerPasses: true, otherLintRefused: 1, clippyKeyRefused: 1, bannedMethodRefused: 1, undeclaredRefused: 1, emptyDeclaration: 2 };
  });

  await run('ffi-crate-allows-unsafe-only-with-the-ffi-entries', async () => {
    const ffiTable = ({ dropRust = [], dropClippy = [] } = {}) => {
      const rust = { unused_must_use: 'deny', ...FFI.rust };
      const clippy = { ...LINTS.clippy, ...FFI.clippy };
      for (const name of dropRust) delete rust[name];
      for (const name of dropClippy) delete clippy[name];
      return member('ffi', lintTable('lints', { rust, clippy }));
    };
    const config = { 'rightkit-lint.json': JSON.stringify({ ffi: ['crates/ffi'] }) };
    const crate = manifest => ({ 'crates/ffi/Cargo.toml': manifest, 'crates/ffi/src/lib.rs': SOURCE, ...config });
    // No unsafe_code entry, and both FFI entries: clean.
    const ok = checkJson(workspace({ files: crate(ffiTable()) }));
    assert.deepEqual(ok.report.findings, []);
    assert.equal(ok.code, 0);
    assert.equal(ok.report.workspaces[0].members, 3);
    // Each FFI entry is required.
    const noDocs = checkJson(workspace({ files: crate(ffiTable({ dropClippy: ['undocumented_unsafe_blocks'] })) }));
    assert.equal(noDocs.code, 1);
    assert.deepEqual(noDocs.report.findings, [{ ...lintFinding('lint-missing', 'crates/ffi/Cargo.toml', 'clippy', 'undocumented_unsafe_blocks', 'deny', null) }]);
    const noOp = checkJson(workspace({ files: crate(ffiTable({ dropRust: ['unsafe_op_in_unsafe_fn'] })) }));
    assert.deepEqual(noOp.report.findings, [{ ...lintFinding('lint-missing', 'crates/ffi/Cargo.toml', 'rust', 'unsafe_op_in_unsafe_fn', 'deny', null) }]);
    // An FFI crate still carries every other entry.
    const noPanic = checkJson(workspace({ files: crate(ffiTable({ dropClippy: ['panic'] })) }));
    assert.deepEqual(noPanic.report.findings.map(f => [f.kind, f.group, f.name]), [['lint-missing', 'clippy', 'panic']]);
    // It keeps its own table: inheriting the workspace table would forbid unsafe there.
    const inherits = checkJson(workspace({ files: crate(member('ffi')) }));
    assert.equal(inherits.code, 1);
    assert.deepEqual(inherits.report.findings.map(f => [f.kind, f.file, f.entry]), [['ffi-crate-inherits', 'crates/ffi/Cargo.toml', 'crates/ffi']]);
    // A crate that is not declared FFI gets no unsafe allowance: its own table is refused.
    const undeclared = checkJson(workspace({ files: { 'crates/ffi/Cargo.toml': ffiTable(), 'crates/ffi/src/lib.rs': SOURCE } }));
    assert.deepEqual(undeclared.report.findings.map(f => [f.kind, f.file]), [['member-own-table', 'crates/ffi/Cargo.toml']]);
    // The workspace table still forbids unsafe code for everyone else.
    const loosened = checkJson(workspace({ root: rootManifest(without(LINTS, 'rust', 'unsafe_code')), files: crate(ffiTable()) }));
    assert.deepEqual(loosened.report.findings.map(f => [f.kind, f.file, f.name]), [['lint-missing', 'Cargo.toml', 'unsafe_code']]);
    return { ffiClean: true, requiredFfiEntries: 2, otherEntriesStillRequired: true, inheritRefused: true, undeclaredRefused: true, workspaceStillForbids: true };
  });

  await run('apply-writes-missing-settings-and-leaves-the-waiver', async () => {
    const waiverSource = '#[allow(dead_code)]\nfn unused() {}\n';
    const root = rootManifest(withEntry(without(LINTS, 'clippy', 'todo'), 'clippy', 'unwrap_used', 'warn'));
    const dir = workspace({ root, clippy: null, app: member('app', ''), appSource: waiverSource });
    const before = readFileSync(path.join(dir, 'crates/app/src/lib.rs'), 'utf8');
    const first = checkJson(dir);
    assert.equal(first.code, 1);
    assert.deepEqual(first.report.findings.map(f => f.kind).sort(), ['clippy-config-missing', 'lint-missing', 'lint-too-loose', 'member-not-opted-in', 'waiver']);
    const applied = cli(['apply', '--root', dir]);
    assert.equal(applied.code, 0, applied.stderr);
    assert.equal(applied.stderr, '');
    assert.equal(applied.stdout, `wrote Cargo.toml\nwrote clippy.toml\nwrote crates/app/Cargo.toml\nby hand: crates/app/src/lib.rs:1: lint waiver\n    lint waiver attribute (allow/expect). ${message('allow_attributes')}\n`);
    // The waiver is untouched, and it is the only finding left.
    assert.equal(readFileSync(path.join(dir, 'crates/app/src/lib.rs'), 'utf8'), before);
    const manifest = readFileSync(path.join(dir, 'Cargo.toml'), 'utf8');
    assert.match(manifest, /^todo = "deny"$/m);
    assert.match(manifest, /^unwrap_used = "deny"$/m);
    assert.doesNotMatch(manifest, /"warn"/);
    assert.match(readFileSync(path.join(dir, 'crates/app/Cargo.toml'), 'utf8'), /\n\[lints\]\nworkspace = true\n$/);
    const clippy = readFileSync(path.join(dir, 'clippy.toml'), 'utf8');
    for (const [key, value] of Object.entries(CLIPPY_KEYS)) assert.ok(clippy.includes(`${key} = ${value}\n`), key);
    for (const method of BANNED) assert.ok(clippy.includes(`path = "${method}"`), method);
    const second = checkJson(dir);
    assert.equal(second.code, 1);
    assert.deepEqual(second.report.findings.map(f => [f.kind, f.file, f.line]), [['waiver', 'crates/app/src/lib.rs', 1]]);
    // Fixing the waiver in code makes the repository clean, and a second apply has nothing to write.
    writeFileSync(path.join(dir, 'crates/app/src/lib.rs'), SOURCE);
    const clean = checkJson(dir);
    assert.deepEqual([clean.code, clean.report.findings.length], [0, 0]);
    const again = cli(['apply', '--root', dir]);
    assert.deepEqual([again.code, again.stdout, again.stderr], [0, '', '']);
    // A clippy.toml key with the wrong value is not rewritten: it is reported for a person to fix.
    const wrong = workspace({ clippy: clippyToml({ keys: { ...CLIPPY_KEYS, 'allow-panic-in-tests': false } }) });
    const wrongBefore = readFileSync(path.join(wrong, 'clippy.toml'), 'utf8');
    const manual = cli(['apply', '--root', wrong]);
    assert.equal(manual.code, 0);
    assert.equal(manual.stdout, 'by hand: clippy.toml: clippy.toml allow-panic-in-tests must be true\n');
    assert.equal(readFileSync(path.join(wrong, 'clippy.toml'), 'utf8'), wrongBefore);
    return { wrote: 3, waiverLeftInPlace: true, byHandLines: 1, afterApplyFindings: 1, secondApplyWrites: 0, wrongValueNotRewritten: true };
  });

  await run('discovery-config-and-failing-closed', async () => {
    const solo = lints => member('solo', lintTable('lints', lints));
    const files = lints => ({
      'tools/solo/Cargo.toml': solo(lints), 'tools/solo/src/lib.rs': SOURCE, 'tools/solo/clippy.toml': clippyToml(),
      // Build output, vendored code and fixture trees are never checked.
      'target/gen/Cargo.toml': member('gen', ''), 'target/gen/src/lib.rs': '#[allow(unused)]\nfn built() {}\n',
      'node_modules/dep/Cargo.toml': member('dep', ''), 'fixtures/sample/Cargo.toml': member('sample', ''),
    });
    // A standalone crate no workspace lists is checked with its own table standing in for the workspace table.
    const clean = checkJson(workspace({ files: files(LINTS) }));
    assert.equal(clean.code, 0);
    assert.deepEqual(clean.report.findings, []);
    assert.deepEqual([...clean.report.workspaces].sort((a, b) => (a.dir < b.dir ? -1 : 1)), [{ kind: 'workspace', dir: '.', members: 2 }, { kind: 'standalone', dir: 'tools/solo', members: 1 }]);
    const missing = checkJson(workspace({ files: files(without(LINTS, 'clippy', 'todo')) }));
    assert.equal(missing.code, 1);
    assert.deepEqual(missing.report.findings, [{ ...lintFinding('lint-missing', 'tools/solo/Cargo.toml', 'clippy', 'todo', 'deny', null), workspace: 'tools/solo' }]);
    // `workspaces` limits the check to the roots the app names.
    const limited = checkJson(workspace({ files: { ...files(without(LINTS, 'clippy', 'todo')), 'rightkit-lint.json': JSON.stringify({ workspaces: ['.'] }) } }));
    assert.equal(limited.code, 0);
    assert.deepEqual(limited.report.workspaces, [{ kind: 'workspace', dir: '.', members: 2 }]);
    // A declared workspace with no Cargo.toml, a manifest that is not TOML and a rightkit-lint.json that is not JSON are exit 2 with nothing on stdout.
    const refused = [
      workspace({ files: { 'rightkit-lint.json': JSON.stringify({ workspaces: ['engine'] }) } }),
      workspace({ files: { 'tools/broken/Cargo.toml': '[package\nname = "broken"\n' } }),
      workspace({ files: { 'rightkit-lint.json': '{ not json' } }),
    ].map(dir => cli(['check', '--root', dir]));
    for (const out of refused) {
      assert.equal(out.code, 2);
      assert.equal(out.stdout, '');
      assert.ok(out.stderr.startsWith('rightkit-lint: ') && out.stderr.endsWith('\n') && !out.stderr.includes('\n    at '), 'an error line, no stack trace');
    }
    assert.equal(refused[0].stderr, 'rightkit-lint: engine/Cargo.toml: declared workspace has no Cargo.toml\n');
    return { standaloneCrate: 1, standaloneFinding: 1, skippedTrees: 4, workspacesLimited: true, failClosed: 3 };
  });

  await run('comments-ratchet-through-the-installed-bin', async () => {
    const repo = path.join(scratch, 'comments-repo');
    mkdirSync(repo);
    const gitEnv = { ...env, GIT_AUTHOR_NAME: 'fixture', GIT_AUTHOR_EMAIL: 'fixture@example.invalid', GIT_COMMITTER_NAME: 'fixture', GIT_COMMITTER_EMAIL: 'fixture@example.invalid' };
    const git = (...args) => { const child = spawnSync('git', ['-C', repo, '-c', 'commit.gpgsign=false', ...args], { encoding: 'utf8', windowsHide: true, timeout: 60_000, env: gitEnv }); assert.equal(child.status, 0, `git ${args[0]}`); };
    git('init', '-q');
    write(repo, {
      'src/a.rs': '// one\n// two\nfn a() {}\n',
      'src/u.rs': 'fn u(p: *const u8) -> u8 {\n    // SAFETY: the caller passes a valid pointer\n    unsafe { *p }\n}\n',
      'src/b.py': 'x = 1\n',
      'vendor/v.rs': '// vendored\nfn v() {}\n',
    });
    git('add', '-A');
    git('commit', '-q', '-m', 'fixture');
    const bin = (...args) => cli(['comments', ...args, '--root', repo]);
    const missing = bin('check');
    assert.equal(missing.code, 1);
    assert.equal(missing.stderr, 'no ci/comment-baseline.json; run check --update once\n');
    const adopted = bin('check', '--update');
    assert.equal(adopted.code, 0);
    assert.equal(adopted.stdout, 'baseline written: 2 comment lines in 1 files\n');
    const baseline = JSON.parse(readFileSync(path.join(repo, 'ci', 'comment-baseline.json'), 'utf8'));
    assert.equal(baseline.total, 2);
    assert.deepEqual(baseline.files, { 'src/a.rs': 2 });
    assert.equal(bin('check').code, 0);
    assert.equal(bin('count').stdout.trim().split('\n').at(-1), '2\tcomment lines in 1 files');
    const listed = bin('list', 'src/a.rs').stdout.trim().split('\n').map(line => JSON.parse(line));
    assert.deepEqual(listed.map(row => [row.id, row.lines, row.required]), [['src/a.rs:1', 2, null]]);
    const safety = bin('list', 'src/u.rs').stdout.trim().split('\n').map(line => JSON.parse(line));
    assert.equal(safety.length, 1);
    assert.equal(typeof safety[0].required, 'string');
    writeFileSync(path.join(repo, 'src', 'b.py'), '# new\nx = 1\n');
    const grown = bin('check');
    assert.equal(grown.code, 1);
    assert.ok(grown.stderr.includes('COMMENT src/b.py: 0 allowed, 1 found\n'));
    const raised = bin('check', '--update');
    assert.equal(raised.code, 1);
    assert.ok(raised.stderr.includes('RAISED src/b.py: 0 allowed, 1 found\n'));
    assert.deepEqual(JSON.parse(readFileSync(path.join(repo, 'ci', 'comment-baseline.json'), 'utf8')).files, { 'src/a.rs': 2 });
    writeFileSync(path.join(repo, 'src', 'b.py'), 'x = 1\n');
    const stripped = bin('strip', 'src/a.rs', 'src/u.rs');
    assert.equal(stripped.code, 0);
    assert.equal(stripped.stdout, '2\tsrc/a.rs\n2 lines removed\n');
    assert.equal(readFileSync(path.join(repo, 'src', 'a.rs'), 'utf8'), 'fn a() {}\n');
    assert.ok(readFileSync(path.join(repo, 'src', 'u.rs'), 'utf8').includes('// SAFETY: the caller passes a valid pointer'));
    const verified = bin('verify');
    assert.equal(verified.code, 0);
    assert.equal(verified.stdout, '1 changed file(s), 0 with a change that is not a comment or layout\n');
    writeFileSync(path.join(repo, 'src', 'a.rs'), 'fn a() -> u8 { 2 }\n');
    const changed = bin('verify');
    assert.equal(changed.code, 1);
    assert.ok(changed.stderr.includes('CODE CHANGED src/a.rs\n'));
    writeFileSync(path.join(repo, 'src', 'a.rs'), 'fn a() {}\n');
    const lowered = bin('check', '--update');
    assert.equal(lowered.code, 0);
    assert.equal(lowered.stdout, 'baseline written: 0 comment lines in 0 files\n');
    assert.equal(comments.analyse('x.rs', '// a\n// b\nfn f() {}\n').lines, 2);
    assert.equal(comments.languageOf('x.toml'), null);
    return { baselineWritten: 2, vendoredIgnored: 1, safetyKept: 1, gained: 1, raiseRefused: true, stripped: 2, codeChangeCaught: true, lowered: 0 };
  });

  await run('docs-ratchet-through-the-installed-bin', async () => {
    const dir = write(path.join(scratch, 'docs-tree'), {
      'AGENTS.md': '- Keep every rule in exactly one file.\n',
      'docs/guide.md': 'not agent prose\n',
    });
    const bin = (...args) => cli(['docs', ...args, '--root', dir]);
    const missing = bin('check');
    assert.equal(missing.code, 1);
    assert.ok(missing.stderr.includes('no ci/text-baseline.json; run docs check --update once\n'));
    const size = Buffer.byteLength('- Keep every rule in exactly one file.\n');
    const adopted = bin('check', '--update');
    assert.equal(adopted.code, 0, adopted.stderr);
    assert.equal(adopted.stdout, `baseline written: ${size} bytes in 1 prose files\n`);
    assert.equal(bin('check').code, 0);
    const report = JSON.parse(bin('report').stdout);
    assert.equal(report.total, size);
    assert.deepEqual(report.budget, { total: size, headroom: 0 });
    assert.deepEqual(report.files.map(f => f.path), ['AGENTS.md']);
    write(dir, { 'AGENTS.md': '- Keep every rule in exactly one file.\n- Read `docs/missing.md` first.\n' });
    const grown = bin('check');
    assert.equal(grown.code, 1);
    assert.ok(grown.stderr.includes(`OVER AGENTS.md: ${size} bytes allowed,`));
    assert.ok(grown.stderr.includes('DEAD AGENTS.md:2: `docs/missing.md` does not exist\n'));
    const raised = bin('check', '--update');
    assert.equal(raised.code, 1);
    assert.ok(raised.stderr.includes('the baseline only goes down; shorten the prose first\n'));
    write(dir, { 'AGENTS.md': '- Keep every rule in exactly one file.\n', 'sub/AGENTS.md': '- Keep every rule in exactly one file.\n' });
    const duplicated = bin('check');
    assert.equal(duplicated.code, 1);
    assert.ok(duplicated.stderr.includes('DUPLICATE "'));
    assert.ok(duplicated.stderr.includes('AGENTS.md:1, sub/AGENTS.md:1') || duplicated.stderr.includes('sub/AGENTS.md:1, AGENTS.md:1'));
    assert.equal(docs.globToRegExp('**/SKILL.md').test('a/b/SKILL.md'), true);
    return { baselineWritten: size, overBudget: true, deadReference: 1, raiseRefused: true, duplicateRule: 1 };
  });

  await run('admission-from-the-ownership-file-only', async () => {
    const owned = (name) => JSON.stringify({ package: name, capabilities: [{ capability: 'fixture', summary: 'a fixture unit' }] });
    const dir = write(path.join(scratch, 'admission-tree'), {
      'crates/good/Cargo.toml': '[package]\nname = "good"\nversion = "0.1.0"\n',
      'crates/good/rightkit-ownership.json': owned('good'),
      'crates/metadata-only/Cargo.toml': '[package]\nname = "metadata-only"\nversion = "0.1.0"\n\n[package.metadata.rightkit]\nowner = "someone"\n',
      'packages/web/package.json': JSON.stringify({ name: '@fixture/web', version: '0.1.0' }),
      'packages/web/rightkit-ownership.json': owned('@fixture/other'),
    });
    const bin = (...args) => cli(['admission', ...args, '--root', dir]);
    const report = bin('--json');
    assert.equal(report.code, 1);
    const parsed = JSON.parse(report.stdout);
    assert.equal(parsed.units, 3);
    const kinds = parsed.findings.map(f => `${f.unit}:${f.kind}`).sort();
    assert.deepEqual(kinds, ['@fixture/web:ownership-name', 'metadata-only:metadata-admission-key', 'metadata-only:ownership-missing']);
    const text = bin();
    assert.equal(text.code, 1);
    assert.ok(text.stdout.endsWith('rightkit-lint admission: 3 unit(s); 3 finding(s)\n'));
    write(dir, {
      'crates/metadata-only/Cargo.toml': '[package]\nname = "metadata-only"\nversion = "0.1.0"\n',
      'crates/metadata-only/rightkit-ownership.json': owned('metadata-only'),
      'packages/web/rightkit-ownership.json': owned('@fixture/web'),
    });
    const clean = bin();
    assert.equal(clean.code, 0);
    assert.equal(clean.stdout, 'rightkit-lint admission: 3 unit(s); 0 finding(s)\n');
    const bad = cli(['admission', '--bogus']);
    assert.equal(bad.code, 64);
    return { units: 3, findings: 3, metadataNeverAdmits: true, clean: 0 };
  });

  stage = 'qualification-complete';
  result.ok = true;
} catch {
  result.errors.push({ stage, code: 'consumer-assertion-failed' });
  process.exitCode = 1;
} finally {
  if (scratch) rmSync(scratch, { recursive: true, force: true });
}
process.stdout.write(`${JSON.stringify(result)}\n`);

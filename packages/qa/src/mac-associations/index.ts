/**
 * macOS file-association matrix (read-only by default).
 *
 * It snapshots LaunchServices into a receipt, inspects two installed apps (a subject under test and
 * a rival that may claim the same content types), resolves an optional fixture with mdls, and reports
 * which matrix stages are runnable. Mutating operations need `apply` and are limited to explicit
 * `lsregister` and LSHandlers restore requests. The harness never installs or removes apps, edits user
 * documents, resets LaunchServices or kills Finder. Install, update and open steps stay manual: they
 * are only ever PASS when external evidence that meets the scenario's requirements is supplied.
 *
 * Apps, bundle ids, content types and paths come in through `MatrixConfig`; nothing here names a product.
 */
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { platform, release } from 'node:os';
import { spawnSync } from 'node:child_process';

/** One app in the matrix. `key` names it in evidence and receipts; `label` is shown in reasons. */
export interface AppRole {
  key: string;
  label: string;
  path: string;
  bundleId?: string;
}

/** What the matrix is about. Validated by `parseMatrixConfig` before any use. */
export interface MatrixConfig {
  contract: string;
  utis: string[];
  subject: AppRole;
  rival: AppRole;
}

export interface RunOptions {
  apply: boolean;
  output: string | null;
  scenario: string;
  fixture: string | null;
  evidence: string | null;
  register: string[];
  unregister: string[];
  restore: string | null;
  validate: string | null;
  subjectPath: string | null;
  rivalPath: string | null;
}

export const LAUNCH_SERVICES_DOMAIN = 'com.apple.LaunchServices/com.apple.launchservices.secure';
const LSREGISTER_CANDIDATES = [
  '/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister',
];
const LETTERS = ['A', 'B', 'C', 'D', 'E'] as const;

// Evidence, plist and receipt values are JSON from outside the harness. Their shapes are checked by
// `validateScenarioEvidence` and `parseMatrixConfig`, so they are carried as `any` here.
type Json = any;

export function usage(): string {
  return `Usage: rightkit-qa-mac-associations --config <matrix.json> --output <receipt.json>
  [--scenario A|B|C|D|E|all] [--fixture <path>] [--subject <app>] [--rival <app>]
  [--register <app>] [--unregister <app>] [--restore <snapshot.plist>] [--evidence <matrix.json>] [--apply]
  rightkit-qa-mac-associations --config <matrix.json> --validate <evidence.json>

Default mode is read-only. --apply is required for explicit --register, --unregister, or --restore.
The harness never installs/removes applications, edits user documents, resets LaunchServices, or
kills Finder. Install, update and open steps remain manual and are never auto-claimed PASS.`;
}

function fail(message: string): never {
  throw new Error(message);
}

/** Validate the matrix config file (typed data from outside the process). */
export function parseMatrixConfig(input: unknown): MatrixConfig {
  if (!input || typeof input !== 'object') fail('matrix config must be a JSON object');
  const config = input as Record<string, Json>;
  if (!hasText(config.contract)) fail('matrix config needs a contract id');
  if (!Array.isArray(config.utis) || config.utis.length === 0 || !config.utis.every(hasText)) {
    fail('matrix config needs a non-empty utis array of strings');
  }
  const role = (name: string): AppRole => {
    const value = config[name];
    if (!value || typeof value !== 'object') fail(`matrix config needs a ${name} object`);
    const { key, label, path, bundleId } = value as Record<string, Json>;
    if (!hasText(key) || !/^[a-z][a-z0-9-]*$/.test(key)) fail(`${name}.key must be a lowercase name`);
    if (!hasText(label)) fail(`${name}.label is required`);
    if (!hasText(path)) fail(`${name}.path is required`);
    if (bundleId !== undefined && !hasText(bundleId)) fail(`${name}.bundleId must be text when given`);
    return { key, label, path, ...(bundleId ? { bundleId } : {}) };
  };
  const subject = role('subject');
  const rival = role('rival');
  if (!subject.bundleId) fail('subject.bundleId is required: the open checks compare it');
  if (subject.key === rival.key) fail('subject and rival need different keys');
  return { contract: config.contract, utis: config.utis, subject, rival };
}

function value(argv: string[], index: number, flag: string): string {
  const next = argv[index + 1];
  if (!next || next.startsWith('--')) fail(`${flag} requires a value`);
  return next;
}

/** Parse the command line. Refusals name the rule that was broken. */
export function parseArgs(argv: string[]): RunOptions & { help?: boolean; config: string | null } {
  const args: RunOptions & { help?: boolean; config: string | null } = {
    apply: false,
    config: null,
    evidence: null,
    fixture: null,
    output: null,
    register: [],
    restore: null,
    scenario: 'all',
    unregister: [],
    validate: null,
    subjectPath: null,
    rivalPath: null,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]!;
    const take = (): string => {
      const v = value(argv, index, arg);
      index += 1;
      return v;
    };
    if (arg === '--apply') args.apply = true;
    else if (arg === '--config') args.config = resolve(take());
    else if (arg === '--fixture') args.fixture = resolve(take());
    else if (arg === '--output') args.output = resolve(take());
    else if (arg === '--evidence') args.evidence = resolve(take());
    else if (arg === '--register') args.register.push(resolve(take()));
    else if (arg === '--unregister') args.unregister.push(resolve(take()));
    else if (arg === '--restore') args.restore = resolve(take());
    else if (arg === '--validate') args.validate = resolve(take());
    else if (arg === '--subject') args.subjectPath = resolve(take());
    else if (arg === '--rival') args.rivalPath = resolve(take());
    else if (arg === '--scenario') {
      args.scenario = take().toUpperCase();
      if (!['A', 'B', 'C', 'D', 'E', 'ALL'].includes(args.scenario)) {
        fail('--scenario must be A, B, C, D, E, or all');
      }
    } else if (arg === '--help' || arg === '-h') return { ...args, help: true };
    else if (arg === '--reset' || arg === '--kill-finder' || arg === '--delete') {
      fail(`${arg} is intentionally unsupported by this safety harness`);
    } else fail(`Unknown argument: ${arg}`);
  }
  if (!args.config) fail('--config is required');
  if (!args.output && !args.validate) fail('--output is required unless --validate is used');
  if (
    args.validate &&
    (args.output || args.apply || args.register.length || args.unregister.length || args.restore)
  ) {
    fail('--validate cannot be combined with output or native operations');
  }
  if (!args.apply && (args.register.length || args.unregister.length || args.restore)) {
    fail('--apply is required for register, unregister, or restore operations');
  }
  return args;
}

interface RunResult {
  status: number | null;
  stdout: string;
  stderr: string;
}

function run(
  command: string,
  argv: string[],
  options: { input?: string | Buffer; allowFailure?: boolean } = {},
): RunResult {
  const result = spawnSync(command, argv, {
    encoding: 'utf8',
    input: options.input,
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  if (result.status !== 0 && options.allowFailure !== true) {
    fail(`${command} ${argv.join(' ')} failed (${result.status}): ${result.stderr || result.stdout}`);
  }
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

export function findLsregister(): string | null {
  if (process.platform !== 'darwin') return null;
  const found = spawnSync('/usr/bin/which', ['lsregister'], { encoding: 'utf8' });
  if (found.status === 0 && found.stdout.trim()) return found.stdout.trim();
  return LSREGISTER_CANDIDATES.find((candidate) => existsSync(candidate)) ?? null;
}

function convertPlistToJson(plist: string): Json {
  const result = run('/usr/bin/plutil', ['-convert', 'json', '-o', '-', '--', '-'], { input: plist });
  return JSON.parse(result.stdout);
}

export function exportLaunchServices(): { available: boolean; reason?: string; plist?: string; json?: Json } {
  if (process.platform !== 'darwin') return { available: false, reason: 'macOS only' };
  const result = run('/usr/bin/defaults', ['export', LAUNCH_SERVICES_DOMAIN, '-']);
  return { available: true, plist: result.stdout, json: convertPlistToJson(result.stdout) };
}

export function handlerRecords(state: Json, utis: string[]): Json[] {
  const records = state?.json?.LSHandlers;
  if (!Array.isArray(records)) return [];
  return records
    .map((record: Json, index: number) => ({
      index,
      uti: record.LSHandlerContentType ?? null,
      roleAll: record.LSHandlerRoleAll ?? null,
      roleEditor: record.LSHandlerRoleEditor ?? null,
      roleViewer: record.LSHandlerRoleViewer ?? null,
    }))
    .filter((record: Json) => record.uti && utis.includes(record.uti));
}

export function preferredHandlers(state: Json, utis: string[]): Json[] {
  return utis.map((uti) => {
    const matches = handlerRecords(state, [uti]);
    const latest = matches.at(-1) ?? null;
    return {
      uti,
      // The default action targets the editor role; all/viewer are fallbacks for older records.
      preferredHandler: latest?.roleEditor ?? latest?.roleAll ?? latest?.roleViewer ?? null,
      records: matches,
    };
  });
}

/** Normalize public NSWorkspace results as authoritative resolved handlers. */
export function resolvedHandlers(
  nsWorkspaceHandlers: Array<{ uti: string; path: string | null; bundleId: string | null; error?: string | null }> = [],
): Json[] {
  return nsWorkspaceHandlers.map(({ uti, path, bundleId, error = null }) => ({
    uti,
    preferredHandler: bundleId,
    path,
    source: 'NSWorkspace',
    error,
  }));
}

/** The configured UTIs, plus the machine's resolved `.md` UTI when it is not already listed. */
export function markdownHandlerUtis(configUtis: string[], resolvedUti: string | null | undefined): string[] {
  const utis = [...configUtis];
  if (typeof resolvedUti === 'string' && resolvedUti && !utis.includes(resolvedUti)) utis.push(resolvedUti);
  return utis;
}

function parseRawMdls(path: string, key: string): { value?: string | null; error?: string } {
  const result = run('/usr/bin/mdls', ['-raw', '-name', key, path], { allowFailure: true });
  if (result.status !== 0) return { value: null, error: (result.stderr || result.stdout).trim() };
  const raw = result.stdout.trim();
  if (raw === '(null)' || raw === 'null') return { value: null };
  return { value: raw };
}

/** Read-only per-file LaunchServices override diagnostic. */
export function queryFileOverride(path: string | null): Json {
  if (!path) return null;
  if (process.platform !== 'darwin') return { path, available: false, present: null, reason: 'macOS only' };
  if (!existsSync(path) || !statSync(path).isFile()) {
    return { path, available: true, present: false, reason: 'fixture is not a file' };
  }
  // -px keeps binary plist payloads lossless while remaining safe to put in JSON receipts.
  const result = run('/usr/bin/xattr', ['-px', 'com.apple.LaunchServices.OpenWith', path], { allowFailure: true });
  const text = result.status === 0 ? result.stdout.trim().replace(/\s+/g, '') : null;
  const bytes = text && /^[0-9a-f]+$/i.test(text) ? Buffer.from(text, 'hex') : null;
  let plist: Json = null;
  if (bytes?.length) {
    const converted = run('/usr/bin/plutil', ['-convert', 'json', '-o', '-', '--', '-'], {
      input: bytes,
      allowFailure: true,
    });
    if (converted.status === 0) {
      try {
        plist = JSON.parse(converted.stdout);
      } catch {
        plist = null;
      }
    }
  }
  return {
    path,
    available: true,
    present: result.status === 0,
    value: text,
    valueEncoding: 'hex',
    byteLength: bytes?.length ?? 0,
    plist,
    error: result.status === 0 ? null : (result.stderr || result.stdout).trim() || null,
  };
}

export function inspectFixture(path: string | null): Json {
  if (!path) return null;
  if (!existsSync(path) || !statSync(path).isFile()) {
    return { path, exists: false, error: 'fixture is not a file' };
  }
  return {
    path,
    exists: true,
    contentType: parseRawMdls(path, 'kMDItemContentType'),
    contentTypeTree: parseRawMdls(path, 'kMDItemContentTypeTree'),
  };
}

export function queryFixtureHandler(path: string | null): Json {
  if (!path || process.platform !== 'darwin' || !existsSync(path)) return null;
  const source = [
    'import AppKit',
    'let path = CommandLine.arguments[1]',
    'let url = URL(fileURLWithPath: path)',
    'print(NSWorkspace.shared.urlForApplication(toOpen: url)?.path ?? "")',
  ].join('\n');
  const result = run('/usr/bin/swift', ['-', path], { input: source, allowFailure: true });
  if (result.status !== 0) return { fixturePath: path, path: null, error: (result.stderr || result.stdout).trim() };
  const applicationPath = result.stdout.trim() || null;
  return {
    fixturePath: path,
    path: applicationPath,
    bundleId: applicationPath ? (plistJson(join(applicationPath, 'Contents', 'Info.plist'))?.CFBundleIdentifier ?? null) : null,
  };
}

/** Query current handlers through the same public NSWorkspace API the app uses. */
export function queryNsWorkspaceHandlers(
  utis: string[],
): Array<{ uti: string; path: string | null; bundleId: string | null; error?: string }> {
  if (process.platform !== 'darwin') return [];
  const source = [
    'import AppKit',
    'import UniformTypeIdentifiers',
    'for identifier in CommandLine.arguments.dropFirst() {',
    '  let type = UTType(importedAs: identifier)',
    '  let path = NSWorkspace.shared.urlForApplication(toOpen: type)?.path ?? ""',
    '  print(identifier + "\\t" + path)',
    '}',
  ].join('\n');
  const result = run('/usr/bin/swift', ['-', ...utis], { input: source, allowFailure: true });
  if (result.status !== 0) {
    return utis.map((uti) => ({ uti, path: null, bundleId: null, error: (result.stderr || result.stdout).trim() }));
  }
  const paths = new Map(
    result.stdout
      .trim()
      .split('\n')
      .filter(Boolean)
      .map((line) => {
        const [uti, ...parts] = line.split('\t');
        return [uti, parts.join('\t') || null] as const;
      }),
  );
  return utis.map((uti) => {
    const applicationPath = paths.get(uti) ?? null;
    return {
      uti,
      path: applicationPath,
      bundleId: applicationPath ? (plistJson(join(applicationPath, 'Contents', 'Info.plist'))?.CFBundleIdentifier ?? null) : null,
    };
  });
}

function plistJson(path: string): Json {
  if (!existsSync(path)) return null;
  const result = run('/usr/bin/plutil', ['-convert', 'json', '-o', '-', path], { allowFailure: true });
  if (result.status !== 0) return { error: (result.stderr || result.stdout).trim() };
  return JSON.parse(result.stdout);
}

export function inspectApp(path: string | null, inspectedUtis: string[]): Json {
  if (!path || !existsSync(path)) return { path, installed: false };
  const plistPath = join(path, 'Contents', 'Info.plist');
  const plist = plistJson(plistPath);
  return {
    path,
    installed: true,
    plistPath,
    bundleId: plist?.CFBundleIdentifier ?? null,
    version: plist?.CFBundleShortVersionString ?? plist?.CFBundleVersion ?? null,
    inspectedUtis,
    markdownSupport: (plist?.CFBundleDocumentTypes ?? [])
      .filter((record: Json) => (record.LSItemContentTypes ?? []).some((uti: string) => inspectedUtis.includes(uti)))
      .map((record: Json) => ({
        contentTypes: record.LSItemContentTypes ?? [],
        extensions: record.CFBundleTypeExtensions ?? [],
        rank: record.LSHandlerRank ?? null,
      })),
    exportedTypes: (plist?.UTExportedTypeDeclarations ?? []).map((record: Json) => record.UTTypeIdentifier),
  };
}

/** The `defaults write` argument list that rebuilds a plist value. */
export function defaultsValueArgs(input: Json): string[] {
  if (Array.isArray(input)) return ['-array', ...input.flatMap(defaultsValueArgs)];
  if (input && typeof input === 'object') {
    return [
      '-dict',
      ...Object.entries(input).flatMap(([key, entry]) => [key, ...defaultsValueArgs(entry)]),
    ];
  }
  if (typeof input === 'string') return input.startsWith('-') ? ['-string', input] : [input];
  if (typeof input === 'boolean') return ['-bool', input ? 'true' : 'false'];
  if (typeof input === 'number') return [Number.isInteger(input) ? '-int' : '-float', String(input)];
  return ['-string', ''];
}

function restoreHandlers(snapshotPath: string): { expectedHandlers: Json[]; result: RunResult } {
  const plist = readFileSync(snapshotPath, 'utf8');
  const json = convertPlistToJson(plist);
  if (!Array.isArray(json.LSHandlers)) fail('LaunchServices snapshot has no LSHandlers array');
  return {
    expectedHandlers: json.LSHandlers,
    result: run('/usr/bin/defaults', ['write', LAUNCH_SERVICES_DOMAIN, 'LSHandlers', ...defaultsValueArgs(json.LSHandlers)]),
  };
}

/** What counts as native evidence for one stage. Roles are the config's keys. */
export function scenarioRequirements(config: MatrixConfig): Record<string, { eventKinds: string[]; expectedOpenBundleId?: string; required: string[] }> {
  const s = config.subject.key;
  const r = config.rival.key;
  const open = config.subject.bundleId;
  return {
    A: { eventKinds: ['install'], expectedOpenBundleId: open, required: [
      `before.${s}.installed=false`, `before.${r}.installed=false`, `after.${s}.path/version/sha256`,
      'events[].kind=install with path and observedAt', 'opens[].fixturePath/appPath/bundleId/observedAt',
    ] },
    B: { eventKinds: ['install'], required: [
      `before.${s}.path/version/sha256`, `before.${r}.installed=false`, `after.${s}.path/version/sha256`,
      `after.${r}.path/version/sha256`, 'events[].kind=install with path and observedAt',
      'opens[].fixturePath/appPath/bundleId/observedAt',
    ] },
    C: { eventKinds: ['explicit-default'], expectedOpenBundleId: open, required: [
      `before.${s}.path/version/sha256`, `after.${s}.path/version/sha256`, 'before.handlers and after.handlers',
      'events[].kind=explicit-default with path and observedAt', 'opens[].fixturePath/appPath/bundleId/observedAt',
    ] },
    D: { eventKinds: ['update', 'reinstall'], required: [
      `before.${r}.path/version/sha256`, `after.${r}.path/version/sha256`,
      'events[].kind=update|reinstall with path and observedAt', 'opens[].fixturePath/appPath/bundleId/observedAt',
    ] },
    E: { eventKinds: ['update'], expectedOpenBundleId: open, required: [
      `before.${s}.path/version/sha256`, `after.${s}.path/version/sha256`, 'before.handlers and after.handlers',
      'events[].kind=update with path and observedAt', 'opens[].fixturePath/appPath/bundleId/observedAt',
    ] },
  };
}

function hasText(input: unknown): input is string {
  return typeof input === 'string' && input.trim().length > 0;
}

function validArtifact(input: Json): boolean {
  return Boolean(input && hasText(input.path) && hasText(input.version) && hasText(input.sha256) && /^[0-9a-f]{64}$/i.test(input.sha256));
}

function validObservedEvent(event: Json, allowedKinds: string[]): boolean {
  return Boolean(event && allowedKinds.includes(event.kind) && hasText(event.path) && hasText(event.observedAt));
}

function scenarioArtifact(config: MatrixConfig, letter: string, evidence: Json): Json {
  const role = ['A', 'C', 'E'].includes(letter) ? config.subject.key : config.rival.key;
  return evidence.after?.[role];
}

function artifactChanged(before: Json, after: Json): boolean {
  return validArtifact(before) && validArtifact(after) && (before.version !== after.version || before.sha256 !== after.sha256);
}

export interface EvidenceResult {
  supplied: boolean;
  valid: boolean;
  errors: string[];
  required: string[];
}

/** Validate one externally captured native scenario packet. */
export function validateScenarioEvidence(config: MatrixConfig, letter: string, evidence: Json): EvidenceResult {
  const requirements = scenarioRequirements(config)[letter];
  const s = config.subject.key;
  const r = config.rival.key;
  const errors: string[] = [];
  if (!requirements) errors.push(`unknown scenario ${letter}`);
  if (!evidence || typeof evidence !== 'object') {
    return { supplied: false, valid: false, errors: ['no native evidence packet supplied'], required: requirements?.required ?? [] };
  }
  const before = evidence.before ?? {};
  const after = evidence.after ?? {};
  if (!hasText(evidence.observedAt)) errors.push('observedAt is required');
  if (letter === 'A') {
    if (before[s]?.installed !== false) errors.push(`before.${s}.installed must be false`);
    if (before[r]?.installed !== false) errors.push(`before.${r}.installed must be false`);
    if (!validArtifact(after[s])) errors.push(`after.${s} artifact is incomplete`);
  }
  if (letter === 'B') {
    if (!validArtifact(before[s])) errors.push(`before.${s} artifact is incomplete`);
    if (before[r]?.installed !== false) errors.push(`before.${r}.installed must be false`);
    if (!validArtifact(after[s])) errors.push(`after.${s} artifact is incomplete`);
    if (!validArtifact(after[r])) errors.push(`after.${r} artifact is incomplete`);
  }
  if (letter === 'C' || letter === 'E') {
    if (!validArtifact(before[s])) errors.push(`before.${s} artifact is incomplete`);
    if (!validArtifact(after[s])) errors.push(`after.${s} artifact is incomplete`);
  }
  if (letter === 'D') {
    if (!validArtifact(before[r])) errors.push(`before.${r} artifact is incomplete`);
    if (!validArtifact(after[r])) errors.push(`after.${r} artifact is incomplete`);
  }
  if (letter === 'C' || letter === 'E') {
    if (!Array.isArray(before.handlers)) errors.push('before.handlers is required');
    if (!Array.isArray(after.handlers)) errors.push('after.handlers is required');
  }
  const eventArtifact = scenarioArtifact(config, letter, evidence);
  const observedEvent = Array.isArray(evidence.events)
    ? evidence.events.find(
        (event: Json) =>
          validObservedEvent(event, requirements?.eventKinds ?? []) && validArtifact(eventArtifact) && event.path === eventArtifact.path,
      )
    : undefined;
  if (!observedEvent) errors.push(`an observed event of kind ${(requirements?.eventKinds ?? []).join(' or ')} is required`);
  if (letter === 'D' && observedEvent?.kind === 'update' && !artifactChanged(before[r], after[r])) {
    errors.push(`${config.rival.label} update requires a version or binary SHA-256 delta`);
  }
  if (letter === 'E' && !artifactChanged(before[s], after[s])) {
    errors.push(`${config.subject.label} update requires a version or binary SHA-256 delta`);
  }
  if (!Array.isArray(evidence.opens) || evidence.opens.length === 0) {
    errors.push('at least one open observation is required');
  } else {
    for (const observation of evidence.opens) {
      if (!hasText(observation?.fixturePath)) errors.push('open fixturePath is required');
      if (!hasText(observation?.appPath)) errors.push('open appPath is required');
      if (!hasText(observation?.bundleId)) errors.push('open bundleId is required');
      if (!hasText(observation?.observedAt)) errors.push('open observedAt is required');
    }
    if (requirements?.expectedOpenBundleId && !evidence.opens.some((o: Json) => o.bundleId === requirements.expectedOpenBundleId)) {
      errors.push(`an open observation for ${requirements.expectedOpenBundleId} is required`);
    }
  }
  return { supplied: true, valid: errors.length === 0, errors, required: requirements?.required ?? [] };
}

export function loadScenarioEvidence(path: string | null): Record<string, Json> {
  if (!path) return {};
  const parsed = JSON.parse(readFileSync(path, 'utf8'));
  if (parsed && typeof parsed === 'object' && hasText(parsed.scenario)) return { [parsed.scenario.toUpperCase()]: parsed };
  if (parsed && typeof parsed === 'object' && parsed.scenarios && typeof parsed.scenarios === 'object') return parsed.scenarios;
  return parsed;
}

export interface Installed {
  installed: boolean;
  [key: string]: Json;
}

/** Status of one stage. PASS only when supplied evidence validates; otherwise never more than READY_FOR_MANUAL. */
export function matrixStatus(
  config: MatrixConfig,
  letter: string,
  ctx: { subject: Installed; rival: Installed; fixture: Json; evidence: Json },
): Json {
  const { subject, rival, fixture, evidence } = ctx;
  const sl = config.subject.label;
  const rl = config.rival.label;
  const evidenceStatus = validateScenarioEvidence(config, letter, evidence);
  const hasFixture = fixture?.exists === true;
  const common = {
    scenario: letter,
    [config.subject.key]: subject.installed,
    [config.rival.key]: rival.installed,
    fixture: hasFixture,
    evidence: evidenceStatus,
  };
  if (evidenceStatus.supplied) {
    return evidenceStatus.valid
      ? { ...common, status: 'PASS', reason: 'required native install/update/open evidence validated' }
      : { ...common, status: 'NOT_RUN', reason: 'native evidence rejected: ' + evidenceStatus.errors.join('; ') };
  }
  if (letter === 'A') {
    return !subject.installed || rival.installed
      ? {
          ...common,
          status: 'NOT_RUN',
          reason: !subject.installed
            ? `${sl} is not installed; harness never installs apps`
            : `A requires ${rl} absent; harness never removes apps`,
        }
      : { ...common, status: 'READY_FOR_MANUAL', reason: `${rl} absent; install/open/default steps remain manual` };
  }
  if (letter === 'B') {
    return rival.installed && subject.installed
      ? { ...common, status: 'READY_FOR_MANUAL', reason: `${rl} present; install/launch/open verification remains manual` }
      : { ...common, status: 'NOT_RUN', reason: `B requires ${rl} and ${sl} installed; harness never installs apps` };
  }
  if (letter === 'C') {
    return rival.installed && subject.installed && hasFixture
      ? { ...common, status: 'READY_FOR_MANUAL', reason: 'explicit default action and double-click verification remain manual' }
      : { ...common, status: 'NOT_RUN', reason: `C requires ${rl}, ${sl}, and fixture` };
  }
  if (letter === 'D') {
    return { ...common, status: 'NOT_RUN', reason: `${rl} update/reinstall is manual and never automated` };
  }
  return { ...common, status: 'NOT_RUN', reason: `${sl} in-place update is manual and never automated` };
}

function safeAppPath(appPath: string, operation: 'register' | 'unregister'): string | null {
  if (!appPath.endsWith('.app') || appPath === '/Applications/.app') return 'path must name an explicit .app bundle';
  if (operation === 'register') {
    if (!existsSync(appPath) || !statSync(appPath).isDirectory()) return 'app bundle directory does not exist';
    if (!existsSync(join(appPath, 'Contents', 'Info.plist'))) return 'app bundle has no Contents/Info.plist';
  }
  return null;
}

export interface ScenarioContext {
  selectedScenario: string;
  state: Json;
  afterState: Json;
  handlerUtis: string[];
  fixture: Json;
  fixtureHandler: Json;
  fileOverride: Json;
  nsWorkspaceHandlers: Json[];
  evidence: Record<string, Json>;
  subject: Installed;
  rival: Installed;
}

export function captureScenario(config: MatrixConfig, letter: string, context: ScenarioContext): Json {
  const status = matrixStatus(config, letter, {
    subject: context.subject,
    rival: context.rival,
    fixture: context.fixture,
    evidence: context.evidence?.[letter],
  });
  return {
    ...status,
    selected: context.selectedScenario === 'ALL' || context.selectedScenario === letter,
    observation: {
      resolvedUti: context.fixture?.contentType?.value ?? null,
      fixtureHandler: context.fixtureHandler,
      fileOverride: context.fileOverride,
      nsWorkspaceHandlers: context.nsWorkspaceHandlers,
      handlersBefore: preferredHandlers(context.state, context.handlerUtis),
      handlersAfter: resolvedHandlers(context.nsWorkspaceHandlers),
      legacyHandlersAfter: preferredHandlers(context.afterState, context.handlerUtis),
      handlerListsEqual: compareHandlerLists(context.state?.json?.LSHandlers ?? [], context.afterState?.json?.LSHandlers ?? []),
    },
  };
}

function normalizedJson(input: Json): Json {
  if (Array.isArray(input)) return input.map(normalizedJson);
  if (input && typeof input === 'object') {
    return Object.fromEntries(
      Object.entries(input)
        .sort(([left], [right]) => left.localeCompare(right))
        .map(([key, entry]) => [key, normalizedJson(entry)]),
    );
  }
  return input;
}

/** Compare only the LaunchServices handler list restored by this harness. */
export function compareHandlerLists(expected: Json, observed: Json): boolean {
  return JSON.stringify(normalizedJson(expected)) === JSON.stringify(normalizedJson(observed));
}

function writeNew(path: string, text: string): void {
  writeFileSync(path, text, { flag: 'wx' });
}

/** The matrix run. Returns the validation summary or the path of the written receipt. */
export async function runMatrix(config: MatrixConfig, argv: string[]): Promise<string | Json> {
  const args = parseArgs(argv);
  if ((args as { help?: boolean }).help) return usage();
  if (args.validate) {
    const payload = JSON.parse(readFileSync(args.validate, 'utf8'));
    const scenario = String(payload.scenario ?? 'C').toUpperCase();
    const evidence = validateScenarioEvidence(config, scenario, payload.evidence);
    if (!evidence.valid) fail(`Validation failed: ${evidence.errors.join('; ')}`);
    const matrix = matrixStatus(config, scenario, {
      subject: { installed: true },
      rival: { installed: true },
      fixture: { exists: true },
      evidence: payload.evidence,
    });
    if (matrix.status !== 'PASS') fail(`Validation did not produce PASS: ${matrix.status}`);
    return { mode: 'validate', status: 'PASS', scenario, evidence, matrix };
  }
  if (process.platform !== 'darwin') fail('the association harness supports macOS only');
  const output = args.output!;
  const subjectPath = args.subjectPath ?? config.subject.path;
  const rivalPath = args.rivalPath ?? config.rival.path;
  const state = exportLaunchServices();
  const evidence = loadScenarioEvidence(args.evidence);
  const fixture = inspectFixture(args.fixture);
  const fixtureHandler = queryFixtureHandler(args.fixture);
  const handlerUtis = markdownHandlerUtis(config.utis, fixture?.contentType?.value ?? null);
  const nsWorkspaceHandlers = queryNsWorkspaceHandlers(handlerUtis);
  const fileOverride = queryFileOverride(args.fixture);
  const subject = inspectApp(subjectPath, handlerUtis);
  const rival = inspectApp(rivalPath, handlerUtis);
  const operations: Json[] = [];
  let restoreExpectedHandlers: Json[] | null = null;
  const snapshotPath = `${output}.launchservices.plist`;
  if (existsSync(snapshotPath)) fail(`Refusing to overwrite existing snapshot: ${snapshotPath}`);
  mkdirSync(dirname(output), { recursive: true });
  writeNew(snapshotPath, state.plist ?? '');

  if (args.apply && args.restore) {
    const restored = restoreHandlers(args.restore);
    restoreExpectedHandlers = restored.expectedHandlers;
    operations.push({
      operation: 'restore-handlers',
      snapshot: args.restore,
      status: restored.result.status === 0 ? 'PASS' : 'FAIL',
    });
  }
  const lsregister = findLsregister();
  for (const [operation, paths] of [
    ['register', args.register],
    ['unregister', args.unregister],
  ] as const) {
    for (const appPath of paths) {
      const unsafeReason = safeAppPath(appPath, operation);
      if (unsafeReason) {
        operations.push({ operation, appPath, status: 'NOT_RUN', reason: unsafeReason });
        continue;
      }
      if (!lsregister) {
        operations.push({ operation, appPath, status: 'NOT_RUN', reason: 'lsregister unavailable on this macOS' });
        continue;
      }
      const flag = operation === 'register' ? '-f' : '-u';
      const result = args.apply ? run(lsregister, [flag, appPath], { allowFailure: true }) : { status: null };
      operations.push({
        operation,
        appPath,
        status: args.apply ? (result.status === 0 ? 'PASS' : 'FAIL') : 'DRY_RUN',
        lsregister,
      });
    }
  }
  const afterState = args.apply && operations.length > 0 ? exportLaunchServices() : state;
  const afterHandlers = afterState.json?.LSHandlers ?? [];
  const restoration =
    args.apply && args.restore
      ? {
          snapshot: args.restore,
          scope: 'LSHandlers',
          expectedHandlers: restoreExpectedHandlers,
          handlersBeforeRestore: state.json?.LSHandlers ?? null,
          handlersAfterRestore: afterHandlers,
          snapshotMatchesAfter: compareHandlerLists(restoreExpectedHandlers, afterHandlers),
          beforeAfterEqual: compareHandlerLists(state.json?.LSHandlers ?? [], afterHandlers),
          matched: compareHandlerLists(restoreExpectedHandlers, afterHandlers),
          status: compareHandlerLists(restoreExpectedHandlers, afterHandlers) ? 'PASS' : 'FAIL',
        }
      : null;
  const scenarioContext: ScenarioContext = {
    selectedScenario: args.scenario,
    state,
    afterState,
    handlerUtis,
    fixture,
    fixtureHandler,
    fileOverride,
    nsWorkspaceHandlers,
    evidence,
    subject,
    rival,
  };
  const receipt = {
    schema_version: 1,
    contract: config.contract,
    generated_at: new Date().toISOString(),
    mode: args.apply ? 'apply' : 'dry-run',
    scenario: args.scenario,
    host: { platform: platform(), release: release(), node: process.version },
    safety: { installsApps: false, removesApps: false, touchesUserDocuments: false, resetsLaunchServices: false, killsFinder: false },
    snapshot: snapshotPath,
    launchServices: {
      domain: LAUNCH_SERVICES_DOMAIN,
      lsregister,
      inspectedUtis: handlerUtis,
      nsWorkspaceHandlers,
      handlersBeforeOperations: preferredHandlers(state, handlerUtis),
      handlers: resolvedHandlers(nsWorkspaceHandlers),
      handlersAfterOperations: resolvedHandlers(nsWorkspaceHandlers),
      legacyHandlersBeforeOperations: preferredHandlers(state, handlerUtis),
      legacyHandlersAfterOperations: preferredHandlers(afterState, handlerUtis),
    },
    fixture,
    fixtureHandler,
    fileOverride,
    apps: { [config.subject.key]: subject, [config.rival.key]: rival },
    operations,
    nativeEvidence: args.evidence ? { path: args.evidence, scenarios: Object.keys(evidence).sort() } : null,
    restoration,
    matrix: Object.fromEntries(LETTERS.map((letter) => [letter, captureScenario(config, letter, scenarioContext)])),
  };
  writeNew(output, `${JSON.stringify(receipt, null, 2)}\n`);
  return `${args.apply ? 'Applied' : 'Recorded dry-run'} association receipt → ${output}`;
}

// Summarises a device JSONL trace and applies evidence gates to it. Which events prove which surface is the app's
// configuration; rows carry `event`, `session_id`, `timestamp`, `engine`, `total_ms` and `chars`.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';

export type TraceEvent = Record<string, unknown>;

/** An event name, or the event name plus fields that must match. */
export type EventMatcher = string | ({ event: string } & Record<string, unknown>);

export type CoverageRule =
  | { all: EventMatcher[] }
  | { any: EventMatcher[] }
  /** These events in order, all with the first one's session id. */
  | { sameSession: string[] }
  /** `then` with a positive `field`, for the session that `mark` named, with no `reset` event in between. */
  | { positiveAfter: { reset: string[]; mark: string; then: string; field: string } }
  /** After `trigger`, the first `started` that follows a `request` belongs to the requested session. */
  | { startsAfter: { trigger: EventMatcher; request: string; started: string } }
  /** `end` arrives for a session that already showed every `seen` event. */
  | { sessionEnds: { seen: string[]; end: string } };

export interface TraceSummaryConfig {
  title: string;
  resultEvents: string[];
  successEvent: string;
  localEnginePrefixes: string[];
  coverage: Record<string, CoverageRule>;
}

export interface TraceGates {
  afterEventIndex?: number;
  maxAgeMinutes?: number;
  maxTranscriptionTotalMs?: number;
  minTranscriptionChars?: number;
  requireLocalModelEngine?: boolean;
  require?: string[];
  reportMd?: string;
}

const REPORTED_FIELDS = ['engine', 'reason', 'recording_ms', 'decode_ms', 'polish_ms', 'total_ms', 'chars', 'error'];

export function loadTraceEvents(text: string, path: string): TraceEvent[] {
  const events: TraceEvent[] = [];
  for (const [index, line] of text.split(/\r\n|\r|\n/).entries()) {
    if (!line.trim()) continue;
    let value: unknown;
    try {
      value = JSON.parse(line);
    } catch (error) {
      // A copy of an appending file can start mid-row: only a non-object first line is dropped.
      if (index === 0 && !line.trimStart().startsWith('{')) continue;
      throw new Error(`Invalid JSONL at ${path}:${index + 1}: ${(error as Error).message}`);
    }
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error(`Invalid trace event at ${path}:${index + 1}: expected object`);
    events.push(value as TraceEvent);
  }
  return events;
}

const matches = (event: TraceEvent, matcher: EventMatcher) =>
  typeof matcher === 'string' ? event.event === matcher : Object.entries(matcher).every(([key, value]) => event[key] === value);

const sessionId = (event: TraceEvent): string | undefined =>
  typeof event.session_id === 'string' && event.session_id ? event.session_id : undefined;

export function covers(events: TraceEvent[], rule: CoverageRule): boolean {
  const seen = (matcher: EventMatcher) => events.some((event) => matches(event, matcher));
  if ('all' in rule) return rule.all.every(seen);
  if ('any' in rule) return rule.any.some(seen);
  if ('sameSession' in rule) {
    let index = 0;
    let active: string | undefined;
    for (const event of events) {
      if (event.event !== rule.sameSession[index]) continue;
      const session = sessionId(event);
      if (session === undefined) continue;
      if (index === 0) active = session;
      else if (session !== active) continue;
      index += 1;
      if (index === rule.sameSession.length) return true;
    }
    return false;
  }
  if ('positiveAfter' in rule) {
    const { reset, mark, then, field } = rule.positiveAfter;
    let marked: string | undefined;
    for (const event of events) {
      const name = event.event as string;
      if (reset.includes(name)) marked = undefined;
      else if (name === mark) marked = sessionId(event);
      else if (name === then && marked) {
        const count = event[field];
        if (sessionId(event) === marked && Number.isInteger(count) && (count as number) > 0) return true;
      }
    }
    return false;
  }
  if ('startsAfter' in rule) {
    const { trigger, request, started } = rule.startsAfter;
    let triggered = false;
    let active: string | undefined;
    for (const event of events) {
      if (!triggered) triggered = matches(event, trigger);
      else if (event.event === request) active = sessionId(event);
      else if (event.event === started && active) return sessionId(event) === active;
    }
    return false;
  }
  const { seen: needed, end } = rule.sessionEnds;
  const sessions = needed.map(() => new Set<string>());
  for (const event of events) {
    const session = sessionId(event);
    if (!session) continue;
    const at = needed.indexOf(event.event as string);
    if (at >= 0) sessions[at].add(session);
    else if (event.event === end && sessions.every((set) => set.has(session))) return true;
  }
  return false;
}

export function coverageFor(events: TraceEvent[], config: TraceSummaryConfig): Record<string, boolean> {
  return Object.fromEntries(Object.entries(config.coverage).map(([name, rule]) => [name, covers(events, rule)]));
}

const yesNo = (value: boolean) => (value ? 'yes' : 'no');
const table = (head: string, rule: string, rows: string[]) => ['', head, rule, ...rows];

/** Prints the summary and returns the exit code: 0 pass, 1 a gate failed, 2 the input could not be used. */
export function summarizeTrace(
  path: string,
  config: TraceSummaryConfig,
  gates: TraceGates = {},
  { out = (line: string) => console.log(line), err = (line: string) => console.error(line), now = Date.now() } = {},
): number {
  const required = gates.require ?? [];
  const unknown = required.filter((name) => !Object.hasOwn(config.coverage, name));
  if (unknown.length) {
    err(`Unknown --require surface: ${unknown.join(', ')} (choose from ${Object.keys(config.coverage).join(', ')})`);
    return 2;
  }
  if (!existsSync(path)) {
    err(`Trace file not found: ${path}`);
    return 2;
  }
  const all = loadTraceEvents(readFileSync(path, 'utf8'), path);
  const after = gates.afterEventIndex;
  if (after !== undefined && (after < 0 || after > all.length)) {
    err(`Invalid --after-event-index ${after}; trace has ${all.length} events`);
    return 2;
  }
  const events = after === undefined ? all : all.slice(after);

  const counts = new Map<string, number>();
  for (const event of events) {
    const name = String(event.event ?? '<missing>');
    counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  const names = [...counts.keys()].sort();
  const stamp = (event: TraceEvent | undefined) => (event ? String(event.timestamp ?? 'unknown') : 'none');
  const first = stamp(events[0]);
  const last = stamp(events.at(-1));
  const failures: string[] = [];

  out(`Dogfood trace summary: ${events.length} events`);
  if (after !== undefined) out(`Baseline: ignored first ${after} of ${all.length} events`);
  out(`Window: ${first} -> ${last}`);
  out('Events:');
  for (const name of names) out(`  ${name}: ${counts.get(name)}`);

  const reversed = [...events].reverse();
  const latest = reversed.find((event) => config.resultEvents.includes(event.event as string));
  const fields = latest ? ['event', ...REPORTED_FIELDS].filter((field) => field in latest) : [];
  if (latest) out(`Latest transcription: ${fields.map((field) => `${field}=${String(latest[field])}`).join(', ')}`);
  const success = reversed.find((event) => event.event === config.successEvent);

  const coverage = coverageFor(events, config);
  out('Coverage:');
  for (const [name, covered] of Object.entries(coverage)) out(`  ${name}: ${yesNo(covered)}`);

  const markers = names.filter((name) => /(_failed|_denied|_blocked_disabled)$/.test(name));
  if (markers.length) {
    out('Failure markers:');
    for (const name of markers) out(`  ${name}: ${counts.get(name)}`);
  }

  if (gates.maxAgeMinutes !== undefined) {
    const value = events.at(-1)?.timestamp;
    const at = typeof value === 'string' && /^\d{4}-\d{2}-\d{2}/.test(value) ? Date.parse(value) : NaN;
    if (!events.length) failures.push('No retained events found for age gate');
    else if (Number.isNaN(at)) failures.push('Latest retained event has no parseable timestamp');
    else {
      const age = (now - at) / 60_000;
      out(`Latest retained event age: ${age.toFixed(1)} minutes`);
      if (age > gates.maxAgeMinutes) failures.push(`Latest retained event is older than ${gates.maxAgeMinutes} minutes`);
    }
  }

  const integerGate = (field: string, gate: string, fails: (value: number) => string | undefined) => {
    if (!success) return void failures.push(`No successful ${config.successEvent} event found for ${gate} gate`);
    const value = success[field];
    if (!Number.isInteger(value)) return void failures.push(`Latest successful transcription has no integer ${field}`);
    out(`Latest successful transcription ${field}: ${value}`);
    const failure = fails(value as number);
    if (failure) failures.push(failure);
  };
  const maxMs = gates.maxTranscriptionTotalMs;
  if (maxMs !== undefined) integerGate('total_ms', 'latency', (ms) => (ms > maxMs ? `Latest successful transcription total_ms exceeds ${maxMs}` : undefined));
  const minChars = gates.minTranscriptionChars;
  if (minChars !== undefined) integerGate('chars', 'character', (chars) => (chars < minChars ? `Latest successful transcription chars below ${minChars}` : undefined));

  if (gates.requireLocalModelEngine) {
    const engine = success?.engine;
    if (!success) failures.push(`No successful ${config.successEvent} event found for local model engine gate`);
    else if (typeof engine !== 'string' || !config.localEnginePrefixes.some((prefix) => engine.startsWith(prefix))) {
      failures.push(`Latest successful transcription engine is not a local model: ${String(engine ?? '<missing>')}`);
    } else out(`Latest successful transcription engine: ${engine}`);
  }

  const missing = required.filter((name) => !coverage[name]);
  if (missing.length) failures.push(`Missing required coverage: ${missing.join(', ')}`);

  if (gates.reportMd) {
    const lines = [`# ${config.title}`, '', `Status: ${failures.length ? 'FAIL' : 'PASS'}`, `Trace: \`${path}\``, `Events: ${events.length}`];
    if (after !== undefined) lines.push(`Baseline: ignored first ${after} of ${all.length} events`);
    lines.push(`Window: ${first} -> ${last}`);
    lines.push('', '## Coverage', ...table('| Surface | Covered |', '|---|---|', Object.entries(coverage).map(([name, covered]) => `| \`${name}\` | ${yesNo(covered)} |`)));
    if (required.length) lines.push('', '## Required Gates', ...table('| Surface | Result |', '|---|---|', required.map((name) => `| \`${name}\` | ${coverage[name] ? 'pass' : 'fail'} |`)));
    if (latest) lines.push('', '## Latest Transcription', '', ...fields.map((field) => `- \`${field}\`: ${String(latest[field])}`));
    lines.push('', '## Events', ...table('| Event | Count |', '|---|---:|', names.map((name) => `| \`${name}\` | ${counts.get(name)} |`)));
    if (markers.length) lines.push('', '## Failure Markers', '', ...markers.map((name) => `- \`${name}\`: ${counts.get(name)}`));
    if (failures.length) lines.push('', '## Gate Failures', '', ...failures.map((failure) => `- ${failure}`));
    mkdirSync(dirname(gates.reportMd), { recursive: true });
    writeFileSync(gates.reportMd, `${lines.join('\n')}\n`, 'utf8');
    out(`Dogfood report written to ${gates.reportMd}`);
  }

  for (const failure of failures) err(failure);
  return failures.length ? 1 : 0;
}

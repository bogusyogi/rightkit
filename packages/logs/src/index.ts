export const RIGHTKIT_LOGS_WRITE_COMMAND = 'rightkit_logs_write';
export const RIGHTKIT_LOGS_COLLECT_COMMAND = 'rightkit_logs_collect';
export const RIGHTKIT_LOGS_CLEAR_COMMAND = 'rightkit_logs_clear';
export const RIGHTKIT_LOGS_TAIL_COMMAND = 'rightkit_logs_tail';
export const RIGHTKIT_LOGS_CLEAR_NAMED_COMMAND = 'rightkit_logs_clear_named';
export const RIGHTKIT_LOGS_REVEAL_COMMAND = 'rightkit_logs_reveal';

export type LogLevel = 'trace' | 'debug' | 'info' | 'warn' | 'error';
export type LogFieldValue = string | number | boolean | null | LogFieldValue[] | { [key: string]: LogFieldValue };
export type LogFields = Record<string, unknown>;

export interface StructuredLogEvent {
  schema_version: 1;
  ts_ms: number;
  level: LogLevel;
  event: string;
  [field: string]: unknown;
}

export type LogsInvoke = <T = unknown>(
  command: string,
  args?: Record<string, unknown>,
) => Promise<T>;

export interface LogsClientConfig {
  /** Tauri invoke adapter. Injected so this package has no Tauri or network dependency. */
  invoke: LogsInvoke;
  /** Closed, app-owned set of content-free field names allowed onto disk. */
  allowedFields: readonly string[];
  /** Delivery queue bound. Oldest events are dropped with a content-free marker. */
  maxBufferedEvents?: number;
  /** Flush cadence. Set to 0 when the host flushes explicitly. */
  flushIntervalMs?: number;
  /** Injectable clock for deterministic tests. */
  now?: () => number;
}

export interface LogsClient {
  log(level: LogLevel, event: string, fields?: LogFields): void;
  trace(event: string, fields?: LogFields): void;
  debug(event: string, fields?: LogFields): void;
  info(event: string, fields?: LogFields): void;
  warn(event: string, fields?: LogFields): void;
  error(event: string, fields?: LogFields): void;
  flush(): Promise<void>;
  collectDiagnostics<T = unknown>(): Promise<T>;
  clear(): Promise<void>;
}

const RESERVED_FIELDS = new Set(['schema_version', 'ts_ms', 'level', 'event']);
const SENSITIVE_EXACT = new Set([
  'api_key', 'authorization', 'body', 'clipboard', 'completion', 'content',
  'cookie', 'last_transcript', 'message', 'password', 'prompt', 'recognized_text',
  'refresh_token', 'transcript', 'window_title',
]);
const SENSITIVE_FRAGMENTS = ['secret', 'password', 'api_key', 'token', 'credential', 'private_key', 'privatekey'];
// Innocuous correlation identifiers, preserved exactly as the Rust policy does;
// session secrets (session_secret, session_token) still match the fragments.
const PRESERVED_KEYS = new Set(['session_id', 'request_id', 'trace_id']);

function sensitiveKey(key: string): boolean {
  const normalized = key.toLowerCase().replaceAll('-', '_');
  if (PRESERVED_KEYS.has(normalized)) return false;
  return SENSITIVE_EXACT.has(normalized)
    || SENSITIVE_FRAGMENTS.some((fragment) => normalized.includes(fragment));
}

const SECRET_PARAM_NAMES = new Set([
  'access_token', 'refresh_token', 'id_token', 'client_secret', 'code_verifier',
  'assertion', 'api_key', 'apikey', 'password', 'secret', 'token', 'code', 'state', 'key',
]);
const CREDENTIAL_PREFIXES = [
  'sk-', 'sk_', 'gsk_', 'csk-', 'ghp_', 'gho_', 'github_pat_', 'xoxb-', 'xoxp-', 'AKIA', 'AIza', 'nvapi-', 'eyJ',
];

function redactUrlToken(token: string): string {
  const beforeFragment = token.split('#')[0] ?? token;
  const queryAt = beforeFragment.indexOf('?');
  const head = queryAt >= 0 ? beforeFragment.slice(0, queryAt) : beforeFragment;
  const slashAt = head.indexOf('/');
  const authority = slashAt >= 0 ? head.slice(0, slashAt) : head;
  const path = slashAt >= 0 ? head.slice(slashAt) : '';
  const hostPort = authority.split('@').at(-1) ?? authority;
  return `${hostPort}${path}${queryAt >= 0 ? '?[redacted]' : ''}`;
}

// Characters that end a URL wherever they are, and those that also end one without a query.
const URL_HARD_END = /[\s"<>`]/;
const URL_END = /[\s"<>`)\]},']/;

function searchFrom(text: string, pattern: RegExp, from: number): number {
  const at = text.slice(from).search(pattern);
  return at < 0 ? text.length : from + at;
}

/**
 * Length of the URL at the start of `after`, the text following `://`, as Rust `url_token_end`:
 * a comma, bracket or apostrophe does not end a URL inside its userinfo, nor one that goes on to
 * a query or fragment. Where prose and URL cannot be told apart, more is redacted.
 */
function urlTokenEnd(after: string): number {
  const run = after.slice(0, searchFrom(after, URL_HARD_END, 0));
  const authority = run.slice(0, searchFrom(run, /[/?#]/, 0));
  let from = authority.lastIndexOf('@') + 1;
  if (after[from] === '[') {
    // A bracketed IPv6 host: its `]` does not end the URL.
    const close = after.indexOf(']', from);
    if (close >= 0 && !URL_END.test(after.slice(from + 1, close))) from = close + 1;
  }
  const end = searchFrom(after, URL_END, from);
  const mark = searchFrom(run, /[?#]/, from);
  if (mark === run.length) return end;
  // A second URL before the `?` is redacted on its own, so that it loses its userinfo too.
  if (mark > end && run.slice(end, mark).includes('://')) return end;
  const core = run.replace(/[)\]},'.;:]+$/, '').length;
  return searchFrom(run, /[)\]},']/, core);
}

function redactUrls(text: string): string {
  const scheme = /[A-Za-z][A-Za-z0-9+.-]*:\/\//g;
  let withUrls = '';
  let copied = 0;
  for (let match = scheme.exec(text); match; match = scheme.exec(text)) {
    const start = match.index + match[0].length;
    const end = start + urlTokenEnd(text.slice(start));
    withUrls += text.slice(copied, start) + redactUrlToken(text.slice(start, end));
    copied = end;
    scheme.lastIndex = end;
  }
  withUrls += text.slice(copied);
  return withUrls.replace(
    /(^|[?&\s;,"'({])([A-Za-z0-9_-]+)=([^\s&"';,)}]+)/g,
    (match, boundary: string, name: string) =>
      SECRET_PARAM_NAMES.has(name.toLowerCase()) ? `${boundary}${name}=[redacted]` : match,
  );
}

function scrubWord(word: string): string {
  const trimmed = word.replace(/^[.:]+|[.:]+$/g, '');
  if (/^[A-Za-z0-9._%+-]+@[^@\s]+\.[^@\s]+$/.test(trimmed) && !trimmed.split('@')[1]?.startsWith('.')) {
    return '[redacted:email]';
  }
  if (word.length >= 12 && CREDENTIAL_PREFIXES.some((prefix) => word.startsWith(prefix))) {
    return '[redacted:credential]';
  }
  if (word.length >= 20 && word.startsWith('or-') && /[0-9]/.test(word)) return '[redacted:credential]';
  if (/^[0-9]{6,}:[A-Za-z0-9_-]{20,}$/.test(word)) return '[redacted:credential]';
  if (word.length >= 32 && /^[A-Za-z0-9+/=_-]+$/.test(word) && /[0-9]/.test(word) && /[A-Za-z]/.test(word)) {
    return '[redacted:credential]';
  }
  if (/^(?:[0-9]{1,3}\.){3}[0-9]{1,3}$/.test(word.split(':')[0] ?? '')) return '[redacted:ip]';
  return word
    .replace(/(\/Users\/|\/home\/|\/Documents and Settings\/)[^/\s]+/g, '$1<user>')
    .replace(/(\\Users\\)[^\\\s]+/g, '$1<user>');
}

/**
 * Free-text scrub mirroring Rust `rightkit_logs::scrub_text`: URL userinfo,
 * query and fragment removal, OAuth secret parameters, `Bearer` tokens,
 * credential prefixes/JWTs, e-mail, IPv4 and home-directory user segments.
 * The shared parity vectors in the Rust and JS test suites pin the outputs.
 */
export function scrubLogText(text: string): string {
  const urls = redactUrls(text);
  const bearer = urls.replace(/(\bBearer:?\s+)\S+/gi, '$1[redacted:credential]');
  return bearer.replace(/[^\s"'`()<>,;=[\]{}]+/g, (word) => scrubWord(word));
}

/** Deepest nesting kept below a top-level field; deeper values are dropped. */
const MAX_FIELD_DEPTH = 6;
/** Values visited per event across all fields; the rest are dropped. */
const MAX_FIELD_NODES = 512;
/** Keys read from one object; the rest are not visited. */
const MAX_OBJECT_KEYS = 64;

interface SanitizeBudget {
  nodes: number;
  readonly ancestors: Set<object>;
}

function sanitizeValue(
  value: unknown,
  allowed: Set<string>,
  budget: SanitizeBudget,
  depth: number,
): LogFieldValue | undefined {
  if (budget.nodes >= MAX_FIELD_NODES) return undefined;
  budget.nodes += 1;
  if (value === null || typeof value === 'boolean') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  // Scrub before truncating, so a secret cannot survive as a truncated prefix.
  if (typeof value === 'string') return scrubLogText(value.slice(0, 4096)).slice(0, 200);
  if (typeof value !== 'object') return undefined;
  // A cycle or a value nested past the limit is dropped, never walked.
  if (depth >= MAX_FIELD_DEPTH || budget.ancestors.has(value)) return undefined;
  budget.ancestors.add(value);
  try {
    if (Array.isArray(value)) {
      const output: LogFieldValue[] = [];
      for (const item of value.slice(0, 16)) {
        const sanitized = sanitizeValue(item, allowed, budget, depth + 1);
        if (sanitized !== undefined) output.push(sanitized);
      }
      return output;
    }
    const output: Record<string, LogFieldValue> = {};
    for (const key of Object.keys(value).slice(0, MAX_OBJECT_KEYS)) {
      if (!allowed.has(key) || RESERVED_FIELDS.has(key) || sensitiveKey(key)) continue;
      const sanitized = sanitizeValue((value as Record<string, unknown>)[key], allowed, budget, depth + 1);
      if (sanitized !== undefined) output[key] = sanitized;
    }
    return output;
  } finally {
    budget.ancestors.delete(value);
  }
}

function sanitizeFields(fields: LogFields | undefined, allowed: Set<string>): Record<string, LogFieldValue> {
  const output: Record<string, LogFieldValue> = {};
  if (!fields || typeof fields !== 'object') return output;
  const budget: SanitizeBudget = { nodes: 0, ancestors: new Set([fields]) };
  for (const key of Object.keys(fields).slice(0, MAX_OBJECT_KEYS)) {
    if (!allowed.has(key) || RESERVED_FIELDS.has(key) || sensitiveKey(key)) continue;
    const sanitized = sanitizeValue(fields[key], allowed, budget, 0);
    if (sanitized !== undefined) output[key] = sanitized;
  }
  return output;
}

function safeEventName(event: string): string {
  const normalized = event.trim().slice(0, 96);
  return /^[a-zA-Z0-9_.:-]+$/.test(normalized) ? normalized : 'invalid_event_name';
}

export function createLogsClient(config: LogsClientConfig): LogsClient {
  const allowedFields = new Set(config.allowedFields);
  const maxBufferedEvents = Math.max(1, config.maxBufferedEvents ?? 256);
  const flushIntervalMs = Math.max(0, config.flushIntervalMs ?? 250);
  const now = config.now ?? Date.now;
  let queue: StructuredLogEvent[] = [];
  let dropped = 0;
  let failedWrites = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // Every write, collect and clear runs on this chain, one after another, so clear()
  // cannot race an in-flight write and collect sees every event logged before it.
  let tail: Promise<void> = Promise.resolve();

  function serial<T>(operation: () => Promise<T>): Promise<T> {
    const run = tail.then(operation, operation);
    tail = run.then(() => undefined, () => undefined);
    return run;
  }

  function cancelTimer(): void {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  }

  function scheduleFlush(): void {
    if (flushIntervalMs === 0 || timer !== undefined) return;
    timer = setTimeout(() => {
      timer = undefined;
      void flush();
    }, flushIntervalMs);
  }

  function enqueue(event: StructuredLogEvent): void {
    if (queue.length >= maxBufferedEvents) {
      queue.shift();
      dropped += 1;
    }
    queue.push(event);
    scheduleFlush();
  }

  function log(level: LogLevel, event: string, fields?: LogFields): void {
    let sanitized: Record<string, LogFieldValue>;
    try {
      sanitized = sanitizeFields(fields, allowedFields);
    } catch {
      // A throwing getter or proxy must not break the caller; the event keeps no fields.
      sanitized = {};
    }
    enqueue({ schema_version: 1, ts_ms: now(), level, event: safeEventName(event), ...sanitized });
  }

  async function writeQueued(): Promise<void> {
    cancelTimer();
    if (queue.length === 0 && dropped === 0 && failedWrites === 0) return;
    const events = queue;
    queue = [];
    if (dropped > 0 || failedWrites > 0) {
      events.unshift({
        schema_version: 1,
        ts_ms: now(),
        level: 'warn',
        event: 'logs_dropped',
        dropped_count: dropped + failedWrites,
        ...(failedWrites > 0 ? { failed_write_count: failedWrites } : {}),
      });
    }
    const priorLost = dropped + failedWrites;
    dropped = 0;
    failedWrites = 0;
    try {
      await config.invoke(RIGHTKIT_LOGS_WRITE_COMMAND, { events });
    } catch {
      // Local logging must never break the user action that emitted the event. The lost
      // events are counted and reported by the next batch's logs_dropped marker.
      failedWrites += priorLost + events.length - (priorLost > 0 ? 1 : 0);
    }
  }

  function flush(): Promise<void> {
    return serial(writeQueued).finally(() => {
      if (queue.length > 0) scheduleFlush();
    });
  }

  function collectDiagnostics<T = unknown>(): Promise<T> {
    return serial(async () => {
      await writeQueued();
      return config.invoke<T>(RIGHTKIT_LOGS_COLLECT_COMMAND, undefined);
    });
  }

  function clear(): Promise<void> {
    cancelTimer();
    queue = [];
    dropped = 0;
    failedWrites = 0;
    return serial(async () => {
      // Events logged after clear() was called but before it ran stay queued.
      await config.invoke(RIGHTKIT_LOGS_CLEAR_COMMAND, undefined);
    });
  }

  return {
    log,
    trace: (event, fields) => log('trace', event, fields),
    debug: (event, fields) => log('debug', event, fields),
    info: (event, fields) => log('info', event, fields),
    warn: (event, fields) => log('warn', event, fields),
    error: (event, fields) => log('error', event, fields),
    flush,
    collectDiagnostics,
    clear,
  };
}
/** Bytes read from the end of each log when the caller names no size. */
const DEFAULT_TAIL_BYTES = 64 * 1024;

/** One named log as a settings screen lists it. */
export interface NamedLogFile {
  /** The text to show for the log: its `label`, else its name. */
  name: string;
  /** The log's name, which `reveal` takes back. It is not a file system path. */
  path: string;
  tail: string;
}

export interface NamedLogsConfig {
  /** Tauri invoke adapter. */
  invoke: LogsInvoke;
  /** The logs to list, in order. Each `name` is one the host registered natively. */
  logs: readonly { name: string; label?: string }[];
  /** Bytes `list` reads from the end of each log. The host caps a tail at 1 MiB. */
  maxBytes?: number;
  /** The text `list` shows as the tail of a log that could not be read. */
  unavailableText?: string;
}

export interface NamedLogs {
  /** The end of every configured log; one that cannot be read does not hide the others. */
  list(): Promise<NamedLogFile[]>;
  /** Shows a log in the system file manager; takes the `path` of a listed entry. */
  reveal(path: string): Promise<void>;
  /** The end of one log, by name. */
  tail(name: string, maxBytes?: number): Promise<string>;
  /** Deletes one log, by name. */
  clear(name: string): Promise<void>;
}

/** Client for the host's named logs. Only names cross to the host, never a path. */
export function createNamedLogs(config: NamedLogsConfig): NamedLogs {
  const defaultBytes = config.maxBytes ?? DEFAULT_TAIL_BYTES;
  const unavailable = config.unavailableText ?? 'This log could not be read.';
  const tail = (name: string, maxBytes: number = defaultBytes): Promise<string> =>
    config.invoke<string>(RIGHTKIT_LOGS_TAIL_COMMAND, { name, maxBytes });
  return {
    list: () => Promise.all(config.logs.map(async ({ name, label }) => ({
      name: label ?? name,
      path: name,
      tail: await tail(name).catch(() => unavailable),
    }))),
    reveal: async (path) => {
      await config.invoke(RIGHTKIT_LOGS_REVEAL_COMMAND, { name: path });
    },
    tail,
    clear: async (name) => {
      await config.invoke(RIGHTKIT_LOGS_CLEAR_NAMED_COMMAND, { name });
    },
  };
}

export * from './crash.js';
export * from './recorder.js';
export * from './renderer.js';
export * from './report.js';

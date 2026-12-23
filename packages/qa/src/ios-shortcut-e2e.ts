// End-to-end proof of an installed iOS app through its real Shortcut and microphone, driven by `devicectl`. The app's
// identifiers, Shortcut name and trace vocabulary come in as configuration; the trace is a JSONL file in the app group.
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, basename } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export type TraceRow = Record<string, unknown>;

export interface CaptureCheck {
  /** The event that summarises one session's capture. */
  event: string;
  /** Fields that must equal these values. */
  require: Record<string, unknown>;
  /** Fields that must be above zero. */
  positive: string[];
  /** Fields that must be absent or zero. */
  zero: string[];
}

export interface ShortcutE2eConfig {
  bundleId: string;
  appGroup: string;
  processName: string;
  shortcutName: string;
  cancelUrl: string;
  /** Path of the trace inside the app group container. */
  traceFile: string;
  trace: {
    started: string;
    finished: string[];
    ready: string;
    failed: string;
    cancelled: string;
    /** A `failed` event with this `error` still counts as a completed decode. */
    emptyError: string;
    capture: CaptureCheck;
  };
}

export interface ShortcutE2eOptions {
  device: string;
  output: string;
  cold?: boolean;
  entry?: 'shortcut-url' | 'action-button';
  nativeDriver?: string;
  duration?: number;
}

export function parseTraceRows(text: string): { rows: TraceRow[]; malformed: number } {
  const rows: TraceRow[] = [];
  let malformed = 0;
  const lines = text.split(/\r\n|\r|\n/);
  if (lines.at(-1) === '') lines.pop();
  for (const line of lines) {
    try {
      rows.push(JSON.parse(line));
    } catch {
      malformed += 1;
    }
  }
  return { rows, malformed };
}

export function sessionFinished(rows: TraceRow[], session: unknown, finished: string[]): boolean {
  return rows.some((row) => row.session_id === session && finished.includes(row.event as string));
}

/** Why a session's capture and decode do not prove a completed recording, or the two events that do. */
export function judgeSession(rows: TraceRow[], session: unknown, trace: ShortcutE2eConfig['trace']): { summary: TraceRow; terminal: TraceRow } {
  const own = [...rows].reverse().filter((row) => row.session_id === session);
  const summary = own.find((row) => row.event === trace.capture.event);
  const check = trace.capture;
  if (
    !summary ||
    Object.entries(check.require).some(([field, value]) => summary[field] !== value) ||
    check.positive.some((field) => !((summary[field] as number) > 0))
  ) {
    throw new Error('Missing healthy production capture summary');
  }
  if (check.zero.some((field) => Boolean(summary[field]))) throw new Error('Capture conversion errors/drops');
  const terminal = own.find((row) => [trace.ready, trace.failed, trace.cancelled].includes(row.event as string));
  if (!terminal || terminal.event === trace.cancelled) throw new Error('Missing completed decode outcome');
  if (terminal.event === trace.failed && terminal.error !== trace.emptyError) throw new Error(`Decode failed: ${String(terminal.error)}`);
  return { summary, terminal };
}

const sortKeys = (_: string, value: unknown) =>
  value && typeof value === 'object' && !Array.isArray(value)
    ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1)))
    : value;

export async function runShortcutE2e(config: ShortcutE2eConfig, options: ShortcutE2eOptions): Promise<Record<string, unknown>> {
  const { device, output, cold = false, entry = 'shortcut-url', nativeDriver, duration = 4 } = options;
  const { trace } = config;
  mkdirSync(dirname(output), { recursive: true });
  mkdirSync(output);
  const receipt: Record<string, unknown> = {
    status: 'FAIL',
    device,
    cold,
    entry,
    boundary: 'Real installed Shortcut & microphone; ambient audio, no supplied speech/media/accuracy guarantee',
  };
  const at = (name: string) => join(output, name);

  const run = (...args: string[]) => {
    const result = spawnSync('xcrun', ['devicectl', 'device', ...args, '--device', device, '--timeout', '8'], { encoding: 'utf8', timeout: 12_000 });
    if (result.error) throw result.error;
    if (result.status !== 0) throw new Error(result.stderr.trim() || result.stdout.trim());
  };

  const dispatch = (name: string) => {
    if (entry === 'shortcut-url') {
      run('process', 'openURL', `shortcuts://run-shortcut?name=${encodeURIComponent(config.shortcutName)}`, '--json-output', at(`${name}.json`));
      return;
    }
    const command = { id: `${basename(output)}-${name}`, action: 'action', app: 'com.apple.shortcuts', device, delay: 0.5, timeout: 20 };
    const result = spawnSync('python3', [nativeDriver as string, JSON.stringify(command)], { encoding: 'utf8', timeout: 30_000 });
    if (result.error) throw result.error;
    writeFileSync(at(`${name}-driver.log`), result.stdout + result.stderr);
    if (result.status !== 0) throw new Error(`Native Action Button dispatch failed: ${result.stdout}${result.stderr}`);
  };

  const pullEvents = (name: string): TraceRow[] => {
    const target = at(`${name}-private.jsonl`);
    run('copy', 'from', '--domain-type', 'appGroupDataContainer', '--domain-identifier', config.appGroup, '--source', config.traceFile, '--destination', target);
    const { rows, malformed } = parseTraceRows(readFileSync(target, 'utf8'));
    receipt.malformedEvidenceLines = { ...(receipt.malformedEvidenceLines as object), [name]: malformed };
    if (rows.some((row) => row.event === trace.started && !row.session_id)) throw new Error('A start event has no session_id');
    return rows;
  };

  const running = (name: string): { processIdentifier: number }[] => {
    run('info', 'processes', '--search', config.processName, '--json-output', at(name));
    const listed: { processIdentifier: number; executable?: string }[] = JSON.parse(readFileSync(at(name), 'utf8')).result.runningProcesses;
    return listed.filter((process) => (process.executable ?? '').endsWith(`/${config.processName}.app/${config.processName}`));
  };

  const latestStart = (rows: TraceRow[]) => [...rows].reverse().find((row) => row.event === trace.started);
  const finished = (rows: TraceRow[], session: unknown) => sessionFinished(rows, session, trace.finished);

  let opened = false;
  let stopSent = false;
  try {
    const baseline = pullEvents('baseline');
    const active = latestStart(baseline);
    if (active && !finished(baseline, active.session_id)) throw new Error('Recording already active; will not interrupt it');
    run('info', 'apps', '--bundle-id', config.bundleId, '--include-all-apps', '--json-output', at('installed-app.json'));
    if (cold) {
      const pids = running('processes-before.json').map((process) => process.processIdentifier);
      for (const pid of pids) run('process', 'terminate', '--pid', String(pid), '--kill');
      if (running('processes-cold.json').length) throw new Error('Main app process still present');
      receipt.terminatedPIDs = pids;
      receipt.mainAppAbsentBeforeDispatch = true;
    }
    receipt.startedUTC = new Date().toISOString();
    const known = new Set(baseline.filter((row) => row.event === trace.started).map((row) => row.session_id));
    // Dispatch may reach the phone even when its acknowledgement times out. The baseline proved no capture was
    // running, so cleanup always cancels after an attempt.
    opened = true;
    dispatch('start');
    await sleep(duration * 1000);
    let rows = pullEvents('started');
    const starts = rows.filter((row) => row.event === trace.started && !known.has(row.session_id));
    if (starts.length !== 1) throw new Error('Expected exactly one new live recording session');
    const session = starts[0].session_id;
    receipt.sessionID = session;
    // A file copied off the device can lag live state: never toggle again once this session has finished.
    if (finished(rows, session)) throw new Error('Session ended before scheduled Shortcut Stop');
    dispatch('stop');
    stopSent = true;
    await sleep(3000);
    rows = pullEvents('finished');
    const end = performance.now() + 20_000;
    while (!finished(rows, session) && performance.now() < end) {
      await sleep(1000);
      rows = pullEvents('finished');
    }
    if (!finished(rows, session)) throw new Error('Correlated Stop completion timeout');
    const { summary, terminal } = judgeSession(rows, session, trace);
    Object.assign(receipt, { status: 'PASS', capture: summary, terminalEvent: terminal.event, terminalError: terminal.error ?? null, stopSent });
    run('capture', 'screenshot', '--destination', at('terminal-private.png'));
  } catch (error) {
    receipt.status = 'FAIL';
    receipt.error = error instanceof Error ? error.message : String(error);
    throw error;
  } finally {
    if (opened) {
      try {
        // Stop-only cleanup is idempotent and cannot leave a toggle race capturing.
        run('process', 'openURL', config.cancelUrl, '--json-output', at('cleanup.json'));
        await sleep(500);
        const rows = pullEvents('cleanup');
        const latest = latestStart(rows);
        receipt.cleanupConfirmed = !latest || finished(rows, latest.session_id);
      } catch (error) {
        receipt.cleanupError = error instanceof Error ? error.message : String(error);
        receipt.status = 'FAIL';
      }
      if (!receipt.cleanupConfirmed) receipt.status = 'FAIL';
    }
    writeFileSync(at('receipt.json'), `${JSON.stringify(receipt, sortKeys, 2)}\n`);
    console.log(JSON.stringify(receipt));
  }
  return receipt;
}

import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { plistXml, shortcutWorkflow } from '../dist/ios-shortcut-build.js';
import { judgeSession, parseTraceRows, sessionFinished } from '../dist/ios-shortcut-e2e.js';
import { coverageFor, loadTraceEvents, summarizeTrace } from '../dist/ios-trace-summary.js';

test('a shortcut spec becomes intents inside one conditional block', () => {
  const text = { output: 'Text', of: 'B' };
  const workflow = shortcutWorkflow({
    name: 'Demo', appName: 'Demo', bundleId: 'com.example.demo', teamId: 'TEAM000000', clientVersion: '1', minimumClientVersion: 900,
    icon: { glyph: 1, startColor: 0 }, types: ['WFWorkflowTypeShowInSearch'],
    actions: [
      { intent: 'Toggle', id: 'A' },
      { ifHasValue: text, group: 'G', endId: 'E', then: [{ copyToClipboard: text, id: 'C' }, { intent: 'Confirm', id: 'D', parameters: { value: text } }] },
    ],
  });
  const actions = workflow.WFWorkflowActions;
  assert.deepEqual(actions.map((action) => action.WFWorkflowActionIdentifier), [
    'com.example.demo.Toggle', 'is.workflow.actions.conditional', 'is.workflow.actions.setclipboard', 'com.example.demo.Confirm', 'is.workflow.actions.conditional',
  ]);
  assert.equal(actions[3].WFWorkflowActionParameters.value.WFSerializationType, 'WFTextTokenString');
  assert.equal(actions[4].WFWorkflowActionParameters.WFControlFlowMode, 2);
  assert.equal(workflow.WFWorkflowMinimumClientVersionString, '900');
  assert.match(plistXml({ a: '<&>', b: [1, false] }), /<key>a<\/key><string>&lt;&amp;&gt;<\/string><key>b<\/key><array><integer>1<\/integer><false\/><\/array>/);
});

const trace = {
  started: 'start', finished: ['stop', 'cancel'], ready: 'ready', failed: 'failed', cancelled: 'cancel', emptyError: 'empty',
  capture: { event: 'capture', require: { health: 'ok' }, positive: ['samples'], zero: ['drops'] },
};

test('a session passes only with a healthy capture and a completed decode', () => {
  assert.equal(parseTraceRows('tail"}\n{"event":"start"}\n').malformed, 1);
  const row = (event, extra = {}) => ({ event, session_id: 's', ...extra });
  const capture = row('capture', { health: 'ok', samples: 5 });
  assert.equal(sessionFinished([row('stop')], 's', trace.finished), true);
  assert.equal(judgeSession([capture, row('ready')], 's', trace).terminal.event, 'ready');
  assert.equal(judgeSession([capture, row('failed', { error: 'empty' })], 's', trace).terminal.event, 'failed');
  assert.throws(() => judgeSession([row('ready')], 's', trace), /capture summary/);
  assert.throws(() => judgeSession([{ ...capture, drops: 1 }, row('ready')], 's', trace), /errors\/drops/);
  assert.throws(() => judgeSession([capture, row('failed', { error: 'boom' })], 's', trace), /Decode failed: boom/);
  assert.throws(() => judgeSession([capture], 's', trace), /decode outcome/);
});

const summary = {
  title: 'Trace Report', resultEvents: ['ready'], successEvent: 'ready', localEnginePrefixes: ['Local'],
  coverage: {
    all: { all: ['start', 'stop'] },
    any: { any: [{ event: 'invoked', action: 'toggle' }] },
    ordered: { sameSession: ['start', 'stop', 'ready'] },
    copied: { positiveAfter: { reset: ['start'], mark: 'stop', then: 'copied', field: 'chars' } },
    shortcut: { startsAfter: { trigger: { event: 'invoked', action: 'toggle' }, request: 'request', started: 'start' } },
    activity: { sessionEnds: { seen: ['start', 'stop'], end: 'ended' } },
  },
};

const rows = [
  { event: 'invoked', action: 'toggle' },
  { event: 'request', session_id: 's' },
  { event: 'start', session_id: 's' },
  { event: 'stop', session_id: 's' },
  { event: 'ready', session_id: 's', engine: 'Local one', total_ms: 10, chars: 3 },
  { event: 'copied', session_id: 's', chars: 3 },
  { event: 'ended', session_id: 's' },
];

test('coverage rules follow sessions and the gates decide the exit code', () => {
  assert.deepEqual(Object.values(coverageFor(rows, summary)), [true, true, true, true, true, true]);
  const other = rows.map((row) => (row.event === 'stop' ? { ...row, session_id: 't' } : row));
  assert.deepEqual(Object.values(coverageFor(other, summary)), [true, true, false, false, true, false]);
  assert.equal(loadTraceEvents('tail"}\n{"event":"start"}\n', 'x').length, 1);
  assert.throws(() => loadTraceEvents('{"event":"a"}\n{bad\n', 'x'), /Invalid JSONL at x:2/);

  const dir = mkdtempSync(path.join(os.tmpdir(), 'rightkit-trace-'));
  const file = path.join(dir, 'trace.jsonl');
  const report = path.join(dir, 'report.md');
  writeFileSync(file, rows.map((row) => JSON.stringify(row)).join('\n'));
  const quiet = { out: () => {}, err: () => {} };
  assert.equal(summarizeTrace(file, summary, { require: ['ordered'], maxTranscriptionTotalMs: 20, requireLocalModelEngine: true, reportMd: report }, quiet), 0);
  assert.match(readFileSync(report, 'utf8'), /^# Trace Report\n\nStatus: PASS/);
  assert.equal(summarizeTrace(file, summary, { minTranscriptionChars: 4 }, quiet), 1);
  assert.equal(summarizeTrace(file, summary, { require: ['nope'] }, quiet), 2);
  assert.equal(summarizeTrace(path.join(dir, 'gone'), summary, {}, quiet), 2);
});

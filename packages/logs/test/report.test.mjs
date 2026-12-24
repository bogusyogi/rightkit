import { test } from 'node:test';
import assert from 'node:assert/strict';
import { diagnosticReportText, diagnosticSourceLevel } from '../dist/report.js';

test('the report lists each source, then each row', () => {
  const report = {
    generatedMs: 0,
    sources: [{ source: 'log', state: 'ok', count: 1, reason: null }, { source: 'crash', state: 'partial', count: 0, reason: 'locked' }],
    rows: [{ id: '1', timeMs: 0, process: 'app', kind: 'panic', source: 'log', summary: 'boom' }],
  };
  assert.equal(
    diagnosticReportText(report, (source) => source.toUpperCase()),
    'LOG: ok, 1\nCRASH: partial (locked), 0\n\n1970-01-01T00:00:00.000Z  app  panic  boom',
  );
});

test('a source that was not read in full is a warning', () => {
  assert.deepEqual(['ok', 'empty', 'partial', 'unavailable', 'withheld'].map(diagnosticSourceLevel), ['ok', 'ok', 'warn', 'warn', undefined]);
});

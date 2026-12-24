import { it } from 'node:test';
import assert from 'node:assert/strict';
import { diagnosticSourceRevealable } from './report.js';

it('offers every source but an unsupported one for reveal', () => {
  assert.equal(diagnosticSourceRevealable('unsupported'), false);
  for (const state of ['ok', 'empty', 'partial', 'unavailable', 'withheld']) assert.equal(diagnosticSourceRevealable(state), true);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import { explainError, fmtBytes } from '../views/voices-logic.ts';

test('new error codes explain next steps', () => {
  assert.match(explainError('integrity', 'x').next ?? '', /Install/i);
  assert.match(explainError('transport', 'x').next ?? '', /resumes/i);
  assert.equal(fmtBytes(1784704320), '1.78 GB');
  assert.equal(fmtBytes(undefined), '0 KB');
});

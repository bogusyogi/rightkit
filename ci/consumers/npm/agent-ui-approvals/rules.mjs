import assert from 'node:assert/strict';

export async function checkRules(load) {
  const { approvalKind, approvalDisplayDetail, approvalRequestPaths, describeApprovalRequest } = await load('./approvals/lib/toolApproval');
  assert.equal(approvalKind('powershell'), 'command');
  assert.equal(approvalKind('apply_patch'), 'edit');
  assert.equal(approvalKind('web_fetch'), 'browser');
  assert.equal(approvalKind('read_file'), 'other');
  assert.equal(approvalDisplayDetail('shell', '{"command":"git status"}'), 'git status');
  assert.equal(approvalDisplayDetail('write_file', '{"filePath":"src/a.ts"}'), 'src/a.ts');
  assert.equal(approvalDisplayDetail('shell', 'not json'), 'not json');
  assert.deepEqual(approvalRequestPaths('--- a/old.ts\n+++ b/new.ts\n', ['new.ts', null, 'other.ts']), ['new.ts', 'other.ts']);
  assert.deepEqual(approvalRequestPaths('--- a/gone.ts\n+++ /dev/null\n'), []);
  assert.deepEqual(approvalRequestPaths('*** Delete File: docs/x.md'), ['docs/x.md']);
  const card = describeApprovalRequest({ name: 'shell', detail: '{"command":"rm a"}', effects: { changes: ['a'] }, riskLabel: 'high' });
  assert.deepEqual([card.kind, card.shown, card.paths, card.reason], ['command', 'rm a', ['a'], undefined]);
  assert.equal(describeApprovalRequest({ riskLabel: ' deletes a file ' }).reason, 'deletes a file');
  return { rules: 1, cases: 12 };
}

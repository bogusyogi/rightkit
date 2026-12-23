// Reviewed results of the pure functions exported beside the hooks; restoreQueuedMessage writes app stores and is not run.
import assert from 'node:assert/strict';

export async function checkRules(load) {
  let rules = 0;
  let cases = 0;
  const entry = async (subpath, check) => {
    await check(await load(subpath));
    rules += 1;
  };
  const equal = (actual, expected) => {
    assert.deepEqual(actual, expected);
    cases += 1;
  };

  await entry('./hooks/useSessionRail', m => {
    equal([5000, 125000, 3900000, 90000000].map(ms => m.formatElapsed(ms)), ['5s', '2m', '1h 5m', '1d']);
    equal([m.formatElapsed(3900000, true), m.formatElapsed(-1)], ['1h', '0s']);
    equal(['/work/app/', 'C:\\work\\app', '/'].map(m.projectName), ['app', 'app', '/']);
    equal(m.engineHost({ url: 'http://127.0.0.1:4000' }), { local: true, host: '127.0.0.1' });
    equal(m.engineHost({ url: 'https://engine.example.com' }), { local: false, host: 'engine.example.com' });
    equal([m.engineHost(null), m.engineHost({ url: 'not a url' })], [null, null]);
    equal(m.processRunningMs({ runningSeconds: 3 }, 0), 3000);
    equal(m.processRunningMs({ startedAtNs: 2000000000 }, 5000), 3000);
    equal(m.processRunningMs({}, 5000), null);
    equal(m.agentElapsed({ status: 'running', startedAt: 1000, elapsedMs: 100 }, 4000), 3000);
    equal(m.agentElapsed({ status: 'completed', startedAt: 1000, elapsedMs: 100 }, 4000), 100);
    const [row] = m.doneRows([{ id: 't', title: 'Fix bug', doneWhen: ' Tests pass ', state: 'failed' }], null);
    equal([row.key, row.text, row.hint, row.done, row.tone], ['t', 'Tests pass', 'Fix bug', false, 'stop']);
    equal(m.doneRows([], null), []);
  });

  await entry('./hooks/useSessionBranching', m => {
    equal(m.nextResponseForkTitle('Plan', ['Plan']), 'Plan (2)');
    equal(m.nextResponseForkTitle('Plan (2)', ['Plan', 'Plan (2)', 'Plan (4)']), 'Plan (5)');
    equal(m.nextResponseForkTitle('Draft (2)', []), 'Draft (2) (2)');
  });

  return { rules, cases };
}

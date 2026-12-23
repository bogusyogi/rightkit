// Reviewed results of the pure-rule entry points, first half in alphabetical order.
import assert from 'node:assert/strict';

export async function checkRulesA(load) {
  let rules = 0;
  let cases = 0;
  const entry = (subpath) => { rules += 1; return load(subpath); };
  const same = (actual, expected) => { cases += 1; assert.deepStrictEqual(actual, expected); };

  const stream = await entry('./lib/connection/streamRevision2');
  same(stream.STREAM_REVISION_2_ENABLED, false);
  same(stream.HISTORY_POLL_INTERVAL_MS, 1000);
  same(stream.STREAM_DEAD_BOUND_MS, 45000);
  same(['connected', 'reconnecting', 'failed'].map(stream.shouldCatchUpOnStreamState), [false, true, true]);
  const notLive = { error: 'session_not_live', sessionId: 's-1', resumable: true };
  same(stream.parseNonLiveStreamBody(JSON.stringify({ ...notLive, extra: 1 })), notLive);
  same(stream.parseNonLiveStreamBody('<html>Bad gateway</html>'), null);
  same(stream.parseNonLiveStreamBody('null'), null);
  same(stream.parseNonLiveStreamBody(JSON.stringify({ ...notLive, resumable: 'yes' })), null);

  const { extractComponentName } = await entry('./lib/crashSubsystem');
  same(extractComponentName('\n    at Composer (app.js:10:5)\n    at App (app.js:2:1)'), 'Composer');
  same(extractComponentName('\n    in Sidebar (created by App)'), 'Sidebar');
  same(extractComponentName(''), null);
  same(extractComponentName(undefined), null);

  const { positional } = await entry('./lib/positional');
  same(positional(['a', 'a']), [{ position: 0, value: 'a' }, { position: 1, value: 'a' }]);
  same(positional([]), []);

  const { TEMPLATE_CATEGORIES } = await entry('./lib/promptTemplates/templateCategories');
  same(TEMPLATE_CATEGORIES['git-review'], { label: 'Git & Code Review', icon: '@' });
  same(Object.keys(TEMPLATE_CATEGORIES).length, 18);
  same(new Set(Object.values(TEMPLATE_CATEGORIES).map((c) => c.icon)).size, 18);

  const { DECLINED_QUESTION_ANSWER } = await entry('./lib/questionAnswers');
  same(DECLINED_QUESTION_ANSWER, { __declined: true });

  const { runFailureTitle } = await entry('./lib/runFailure');
  same(runFailureTitle('rate_limited'), 'Rate limit reached');
  same(runFailureTitle('auth'), 'Sign-in problem');
  same(runFailureTitle('toString'), 'Run failed');
  same(runFailureTitle(undefined), 'Run failed');

  const runs = await entry('./lib/runRoles');
  same(runs.defaultRoleLabel('security_reviewer'), 'Security reviewer');
  same(runs.defaultRoleLabel(''), '');
  same(runs.DEFAULT_RUN_WORDING.goalUnfinished(null), 'Goal status: unverified.');
  same(runs.DEFAULT_RUN_WORDING.cancelledBy('user'), 'Cancelled by user.');
  let seq = 0;
  const event = ($kind, fields) => {
    seq += 1;
    return { $kind, seq, createdAt: `2026-01-01T00:00:${String(seq).padStart(2, '0')}Z`, ...fields };
  };
  const spawn = (id, role) => event('subAgentSpawned', { subSessionId: id, role, taskTitle: id });
  const done = (id, summary) => event('subAgentCompleted', { subSessionId: id, success: true, summary });
  const events = [
    event('userMessageSubmitted', { text: 'Fix the parser' }),
    spawn('p', 'planner'), done('p', 'planned'),
    spawn('c', 'coder'), done('c', 'edited'),
    spawn('s', 'signoff'), done('s', 'VERDICT: FAIL'),
    event('verificationFinished', { tool: 'signoff', passed: false, summary: '1 test fails', issues: [] }),
    spawn('d', 'debugger'),
  ];
  // Input order must not matter: events are ordered by seq.
  const [run, ...others] = runs.deriveRoleRuns([...events].reverse(), []);
  same(others, []);
  same(run.prompt, 'Fix the parser');
  same(run.steps.map((s) => [s.role, s.stage, s.state]), [
    ['planner', 'plan', 'ok'], ['coder', 'work', 'ok'], ['signoff', 'signoff', 'fail'], ['debugger', 'work', 'run'],
  ]);
  same(runs.runPhases(run).map((p) => [p.label, p.state]), [
    ['Planner', 'ok'], ['Coder', 'ok'], ['Signoff', 'fail'], ['Debugger', 'run'],
  ]);
  same(runs.deriveRoleRuns([events[0]], []), []);
  const verdict = (isWorking) => runs.deriveVerdict({ events, artifacts: [], run, goal: null, isWorking });
  same(verdict(true), { kind: 'fixing', title: 'Fixing failed checks', detail: '1 test fails', issues: [] });
  same(verdict(false), { kind: 'refused', title: 'Incomplete', detail: '1 test fails', issues: [] });
  same(runs.deriveVerdict({ events: [], artifacts: [], run: null, goal: null, isWorking: false }), null);

  return { rules, cases };
}

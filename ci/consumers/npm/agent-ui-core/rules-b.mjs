// Reviewed results of the new pure rules of agent-ui-core, second half alphabetically.
import assert from 'node:assert/strict';

export async function checkRulesB(load) {
  let rules = 0;
  let cases = 0;
  const eq = (actual, expected) => { assert.deepStrictEqual(actual, expected); cases += 1; };
  const use = async (subpath) => { const m = await load(subpath); rules += 1; return m; };
  const at = (s) => `2026-03-01T10:${s}.000Z`;

  {
    const { groupSessionsByFolder, isPinnedSession } = await use('./lib/sessionGroups');
    eq(isPinnedSession({ id: 'p', tags: ['pin'] }), true);
    eq(isPinnedSession({ id: 'q', title: 'spinning' }), false);
    const groups = groupSessionsByFolder([
      { id: 'old', workspaceRoot: 'C:/work/api', updatedAt: at('01:00') },
      { id: 'fork', workspaceRoot: 'C:/work/api', updatedAt: at('03:00'), forkedFromSessionId: 'old' },
      { id: 'loose', workspaceRoot: '', updatedAt: at('02:00') },
    ]);
    eq(groups.map((g) => [g.name, g.rows.map((r) => [r.session.id, r.nested])]),
      [['Ungrouped', [['loose', false]]], ['api', [['old', false], ['fork', true]]]]);
  }
  {
    const m = await use('./lib/settingsModelSelection');
    const small = { id: 'm1', provider: 'acme', modelSlug: 'small' };
    const large = { id: 'm2', provider: 'acme', modelSlug: 'large' };
    const settings = { primaryOrchestratorModelId: 'm1', models: [small, large], agents: [{ id: 'coder', name: 'Coder', modelId: 'm1' }] };
    const pick = m.selectionForEntry(large);
    eq([pick.connectionId, pick.modelId, pick.authority], ['acme', 'large', 'config']);
    eq(m.primarySelectionFromSettings(settings), m.selectionForEntry(small));
    eq(m.roleSelectionsFromSettings(settings), { coder: m.selectionForEntry(small) });
    eq(m.modelChoiceBody(settings, { primarySelection: m.selectionForEntry(small) }), {});
    eq(m.modelChoiceBody(settings, { primarySelection: pick, roleSelections: { coder: null } }),
      { primaryOrchestratorModelId: 'large', modelOverrides: { coder: '' } });
    assert.throws(() => m.modelChoiceBody(settings, { primarySelection: { ...pick, modelId: 'gone' } }), /no model gone/);
    cases += 1;
    eq(m.entryMatchesSelection(large, pick), true);
    eq(m.entryMatchesSelection(large, null), false);
  }
  {
    const { RECONNECT_NOTICE_AFTER_FAILURES, shouldShowStreamReconnecting, historyPollWanted } = await use('./lib/streamStatus');
    eq(RECONNECT_NOTICE_AFTER_FAILURES, 2);
    eq(shouldShowStreamReconnecting({ sessionId: 's', state: 'reconnecting', attempt: 1 }), false);
    eq(shouldShowStreamReconnecting({ sessionId: 's', state: 'reconnecting', attempt: 2 }), true);
    eq(shouldShowStreamReconnecting({ sessionId: 's', state: 'connected', attempt: 5 }), false);
    eq(historyPollWanted('unknown'), true);
    eq(historyPollWanted('connected'), false);
  }
  {
    const { annotateTurns, turnCostUsd, formatSpan, formatClock } = await use('./lib/turnSummary');
    const usage = (s, costUsd) => ({ $kind: 'usageUpdated', createdAt: at(s), costUsd });
    eq(turnCostUsd([usage('00:00', 1), usage('02:00', 1.5)], at('01:00'), false), 0.5);
    eq(turnCostUsd([usage('02:00', 1.5)], at('01:00'), true), 1.5);
    eq(turnCostUsd([usage('02:00', 1.5)], at('01:00'), false), null);
    const turns = annotateTurns([
      { $kind: 'user', id: 'u', content: 'read it', createdAt: at('00:00') },
      { $kind: 'assistant', id: 'a', toolCalls: [{ name: 'read' }], createdAt: at('00:01') },
      { $kind: 'tool', id: 't', createdAt: at('00:04') },
    ], [], 'normal');
    eq(turns.result, { toolCount: 1, startedAt: at('00:00'), endedAt: at('00:04'), costUsd: null });
    eq([turns.resultGroupId, turns.lastGroupId, turns.checkpoints.size], ['processing-a', 'processing-a', 0]);
    eq(formatSpan(at('00:00'), at('00:42')), '42s');
    eq(formatSpan(at('00:00'), at('02:05')), '2m 05s');
    eq(formatSpan(at('01:00'), at('00:00')), null);
    eq(/(14|0?2)\D05/.test(formatClock(new Date(2026, 0, 1, 14, 5).toISOString())), true);
    eq(formatClock('not a date'), null);
  }
  {
    const { voiceFailureText, planDictationInsertion, VOICE_FAILURE_TEXT, HEARDRIGHT_NEEDED_TEXT } = await use('./lib/voice/dictation');
    eq(voiceFailureText({ code: 'mic_denied' }), 'Microphone access was denied.');
    eq(voiceFailureText({ code: 'cancelled' }), null);
    eq(voiceFailureText(new Error('boom')), 'Dictation failed. Try again.');
    eq(VOICE_FAILURE_TEXT.no_host, HEARDRIGHT_NEEDED_TEXT);
    eq(planDictationInsertion('helloworld', { start: 5, end: 5 }, ' big '), { from: 5, to: 5, text: ' big ', caret: 9 });
    eq(planDictationInsertion('', { start: 0, end: 0 }, 'hi'), { from: 0, to: 0, text: 'hi', caret: 2 });
    eq(planDictationInsertion('a', { start: 1, end: 1 }, '   '), null);
  }
  {
    const { samePath } = await use('./lib/worktrees/samePath');
    eq(samePath('\\\\?\\C:\\Repo\\Tree\\'), samePath('c:/repo/tree'));
    eq(samePath('C:/repo/tree') === samePath('C:/repo/tree2'), false);
  }
  return { rules, cases };
}

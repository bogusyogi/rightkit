// Reviewed results of the pure rules behind the new entry points.
import assert from 'node:assert/strict';

export async function checkRules(load) {
  let cases = 0;
  let rules = 0;
  const eq = (actual, expected) => { assert.deepStrictEqual(actual, expected); cases += 1; };
  const rule = async (subpath, check) => { check(await load(subpath)); rules += 1; };

  await rule('./components/activityLabelProjection', m => {
    eq(m.toolNameLeaf('mcp__github__create_issue'), 'create_issue');
    eq(m.humanizeToolName('mcp__github__create_issue'), 'Create issue');
    eq(m.humanizeToolName('  '), 'Tool');
    eq(m.isGenericActivityTitle('command', ' Bash '), true);
    eq(m.isAskUserQuestion({ kind: 'tool', title: 'ask_user_question', complete: false }), true);
    const read = { kind: 'file-read', title: 'read_file', complete: true, arguments: '{"path":"src\\\\app\\\\main.ts"}' };
    eq(m.activityDisplayTitle(read), 'Read main.ts');
    eq(m.activityDisplayTitle({ ...read, complete: false }), 'Reading main.ts');
    eq(m.activityActionLabel(read), 'Read');
    eq(m.activityRowDetail({ kind: 'search', title: 'web_search', complete: true, displayTarget: 'node test runner' }), 'Search for node test runner');
    const edit = { kind: 'file-change', title: 'edit_file', complete: true, fileChanges: [{ path: 'a.ts', additions: 3, deletions: 1 }, { path: 'b.ts', additions: 2, deletions: 0 }] };
    eq(m.activityFileChangeStats(edit), { additions: 5, deletions: 1 });
    eq(m.activityFileChangeStats({ ...edit, failed: true }), null);
  });

  await rule('./components/app/composerBarHelpers', m => {
    eq(m.runLabel('worktree'), 'Worktree');
    eq(m.goalStatusLabel('budget-limited'), 'Goal budget');
    eq(m.goalStatusLabel(null), 'Goal active');
    eq(m.commandTitle({ name: 'code-review' }), 'Code review');
    eq(m.skillStatusLabel({ valid: true, enabled: false }), 'Disabled');
    eq(m.skillToolLabel({ effects: { allowedTools: ['Read', 'Grep', 'Glob', 'Bash'] } }), 'Allows Read, Grep, Glob');
    eq(m.detectComposerMention('open @file:`src/feature flags.ts`'), { kind: 'file', query: 'src/feature flags.ts', start: 5, end: 33, key: '5:file:src/feature flags.ts' });
    eq(m.detectComposerMention('@file a.ts\nthen explain'), null);
    eq(m.filterWorkspaces(['/work/alpha', '/work/beta'], ' BETA '), ['/work/beta']);
  });

  await rule('./components/app/composerIsland/format', m => {
    eq(m.formatElapsed(65_400), '1m 5s');
    eq(m.formatElapsed(-10), '0s');
    eq(m.formatTokens(1500), '1.5k');
    eq(m.formatTokens(2_500_000), '2.50m');
    eq(m.modelLabelPart('  '), 'Model');
  });

  await rule('./components/goals/parser', m => {
    eq(m.parseGoals('[goal-ABC : Complete] tests pass\r\nnot a goal line\n[goal-x1:block] waiting on review'), [
      { id: 'ABC', op: 'complete', evidence: 'tests pass' },
      { id: 'x1', op: 'block', reason: 'waiting on review' },
    ]);
    eq(m.parseGoals('   '), []);
  });

  await rule('./components/review/reviewDiffModel', m => {
    const labels = { changes: 'Changes', line: n => `Line ${n}`, removedLine: n => `Removed line ${n}` };
    const head = { kind: 'hunk', text: '@@ -4,2 +4,2 @@ function add()', oldLine: 4, newLine: 4 };
    const del = { kind: 'del', text: '-a', oldLine: 5, newLine: null };
    const add = { kind: 'add', text: '+b', oldLine: null, newLine: 5 };
    eq(m.groupHunks([{ kind: 'file', text: 'diff --git a/x b/x' }, { kind: 'file', text: 'Binary files differ' }, head, del, add], labels),
      { hunks: [{ key: 'h0', name: 'function add()', lines: [del, add] }], notes: ['Binary files differ'] });
    eq(m.anchorOf(add), 4);
    eq(m.lineLabelOf(del, labels), 'Removed line 5');
    const here = { commentId: 'c1', anchorOffset: 4 };
    const gone = { commentId: 'c2', anchorOffset: 40 };
    const placed = m.placeComments([{ key: 'r1', row: del }, { key: 'r2', row: add }], [here, gone]);
    eq([...placed.placed], [['r2', [here]]]);
    eq(placed.loose, [gone]);
  });

  await rule('./components/review/runChangesStore', m => {
    const started = m.reducer(m.INITIAL_RUN_CHANGES_STATE, { type: 'capture/start', runId: 'run-1', workspaceRoot: '/work' });
    eq([started.runId, started.loading], ['run-1', true]);
    const viewed = m.reducer(started, { type: 'viewed/toggle', key: 'a' });
    eq([...viewed.viewed], ['a']);
    eq([...m.reducer(viewed, { type: 'viewed/toggle', key: 'a' }).viewed], []);
    eq(m.totalAdditionsDeletions([{ additions: 2, deletions: 1 }, { additions: 3, deletions: 4 }]), { additions: 5, deletions: 5 });
    eq(m.findEntriesByClassification(null, []), []);
    eq(m.filterRowsForSearch([{ text: '+const Total = 0' }, { text: ' return' }], ' total '), [{ text: '+const Total = 0' }]);
  });

  await rule('./components/sessionRowState', m => {
    eq(m.rowMarkKind({ title: 't' }, 'needs-input', 'question'), 'question');
    eq(m.rowMarkKind({ title: 't', chatState: { state: 'finished_unread' } }, 'idle', undefined, true), 'finished');
    const labels = { now: 'now', minutes: n => `${n}m`, hours: n => `${n}h`, days: n => `${n}d` };
    const now = Date.parse('2026-01-02T12:00:00Z');
    eq(m.relativeTime('2026-01-02T11:59:30Z', labels, now), 'now');
    eq(m.relativeTime('2026-01-02T09:00:00Z', labels, now), '3h');
    eq(m.relativeTime('not a date', labels, now), '');
    eq(m.hasPinTag({ title: '[PIN] release notes' }), true);
    eq(m.shortModel('vendor/family/model-1'), 'model-1');
    const seen = [];
    m.selectRowOnKey({ key: ' ', preventDefault: () => seen.push('prevented') }, () => seen.push('selected'));
    m.selectRowOnKey({ key: 'a', preventDefault: () => seen.push('prevented') }, () => seen.push('selected'));
    eq(seen, ['prevented', 'selected']);
  });

  await rule('./components/app/usageDerivations', m => {
    const out = m.contextUsage({ contextPercent: 1.4, contextTokens: 100, promptTokens: 20, completionTokens: -5, cacheReadTokens: 7, cacheCreationTokens: 3, costUsd: 0 });
    eq([out.percent, out.totalTokens, out.hasUsage], [100, 130, true]);
    const accounts = [
      { id: 'codex/a', provider: 'codex', label: 'a', ready: true },
      { id: 'codex/b', provider: 'codex', label: 'b', ready: true },
      { id: 'codex/c', provider: 'codex', label: 'c', ready: false },
    ];
    eq(m.rateLimitChoices({ provider: 'codex', account: 'a', accountId: 'codex/a' }, accounts), { name: 'a', others: [accounts[1]] });
  });

  await rule('./components/run/runFacts', m => {
    const agents = [
      { id: '1', startedAt: '2026-01-01T00:00:00Z', endedAt: '2026-01-01T00:00:40Z' },
      { id: '2', startedAt: '2026-01-01T00:00:10Z', endedAt: '2026-01-01T00:01:05Z' },
    ];
    const roster = new Map([['1', { model: 'alpha', costUsd: 1 }], ['2', { model: 'alpha', costUsd: 0.5 }]]);
    eq(m.stepSpan(agents), '1m 05s');
    eq(m.stepSpan([{ id: '3', startedAt: '2026-01-01T00:00:00Z' }]), null);
    eq(m.stepModels(agents, roster), 'alpha');
    eq(m.agentsCost(agents, roster), '$1.50');
    eq(m.agentsCost([...agents, { id: '3' }], roster), null);
    eq(m.readReply('VERDICT: PASS\nCONFIDENCE: 0.85\nAll good.'), { verdict: 'approved', confidencePercent: 85, text: 'All good.' });
  });

  await rule('./hooks/composer/useComposerSelection', m => {
    eq(m.effortTier('smarter'), 'deeper');
    eq(m.orderPermissionModes(['bypass', 'ask', 'plan']), ['plan', 'ask', 'bypass']);
    const picks = [];
    m.modelMenuActions({ activeConductor: 'native', close: () => picks.push('close'), onConductorChange: k => picks.push(k), onConductorModelChange: id => picks.push(id), onConductorModelSelect: () => {} }).chooseNativeModel('m1');
    eq(picks, ['m1', 'close']);
    const state = m.resolveModelSelection({ primaryModelLabel: 'Model One', modelUnavailable: false, modelOptions: [{ id: 'model-1', label: 'Model 1', aliases: ['model one'] }], catalogGroups: [], activeSelection: null });
    eq([state.selectedModelLabel, state.modelStateUnavailable, state.hasConcreteCatalogModels], ['Model 1', false, false]);
  });

  await rule('./lib/composer/attachmentFiles', m => {
    eq(m.validateAttachment(new File(['x'], 'a.png', { type: 'image/png' })), null);
    eq(m.validateAttachment(new File(['x'], 'a.bin')), 'Unsupported type: unknown');
    eq(m.formatAttachmentSize(1023), '1023 B');
    eq(m.formatAttachmentSize(1536), '1.5 KB');
    eq(m.getMediaPreviewKind('application/pdf'), 'file');
    const ref = m.stagedImageReference({ id: 'i1', name: 'my shot.png', mimeType: 'image/png', size: 3, data: 'AAAA' });
    eq([ref.destination, ref.previewUrl], ['attachment://i1/my%20shot.png', 'data:image/png;base64,AAAA']);
  });

  await rule('./lib/shellLayout', m => {
    eq(m.layoutProjectId('  '), 'default');
    eq(m.clampDockSize(900, { min: 200, max: 600 }), 600);
    eq(m.relativeWorkspacePath('C:\\work\\app\\src\\a.ts', 'C:\\work\\app\\'), 'src/a.ts');
    eq(m.sessionShellState({ pane: 'session', messageCount: 0, isWorking: false, hasSelection: true, hasHeaderSelection: true, headerMessageCount: 2, onboarding: false }),
      { fresh: true, canCompact: true, showSessionRail: true });
  });

  await rule('./state/mcpStore', m => {
    eq(m.mcpConfigFromDraft({ type: 'stdio', command: ' node ', args: ' server.js  --stdio ', url: '' }), { type: 'stdio', command: 'node', args: ['server.js', '--stdio'], env: {} });
    eq(m.mcpConfigFromDraft({ type: 'http', url: '  ' }), null);
    eq(m.parseMcpChannels('Desktop, cli  desktop,'), ['desktop', 'cli']);
    const server = { scope: 'workspace', type: 'stdio', name: 's' };
    eq(m.withMcpApprovals([server], { workspaceTrusted: false, pending: [] }), [{ ...server, approval: { status: 'untrusted' } }]);
  });

  return { rules, cases };
}

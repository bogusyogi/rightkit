// Reviewed results of the pure rules behind the settings entry points.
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

  await entry('./components/settings/lsp/lspServers', m => {
    const a = { language: 'go', extensions: ['go'], serverPath: 'gopls', serverArgs: [] };
    const b = { language: 'python', extensions: ['py'], serverPath: 'pylsp', serverArgs: [] };
    equal(m.updateLspServer([a, b], 1, { serverPath: 'pyright' }), [a, { ...b, serverPath: 'pyright' }]);
    equal(m.addLspServer([a]), [a, { language: 'rust', extensions: ['rs'], serverPath: 'rust-analyzer', serverArgs: [] }]);
    equal(m.removeLspServer([a, b], 0), [b]);
    equal(m.parseLspExtensions(' ts, tsx,, '), ['ts', 'tsx']);
    equal(m.parseLspServerArgs('  --stdio   --log-level 2 '), ['--stdio', '--log-level', '2']);
    equal(m.parseLspServerArgs('   '), []);
  });

  await entry('./components/settings/tabs/remote/channelRules', m => {
    equal(['ready', 'notConfigured', 'blocked', 'degraded'].map(m.gatewayChannelReadiness), ['pass', 'block', 'block', 'warn']);
  });

  await entry('./components/settings/tabs/remote/telegramRules', m => {
    equal(m.telegramReadiness({ tokenConfigured: false, allowedUserCount: 0, longPollRequested: false, bindingStoreReadable: true, runtime: null }),
      { bot: 'block', allowedUsers: 'warn', longPoll: 'warn', bindings: 'pass', pollSuccess: 'block', activeChats: 'warn' });
    equal(m.telegramReadiness({ tokenConfigured: true, allowedUserCount: 1, longPollRequested: true, bindingStoreReadable: true, runtime: { lastSuccessAt: '2026-01-01T00:00:00Z', activeChatCount: 2 } }),
      { bot: 'pass', allowedUsers: 'pass', longPoll: 'pass', bindings: 'pass', pollSuccess: 'pass', activeChats: 'pass' });
    equal(m.appendTelegramUserId('11 22,', 33), '11, 22, 33');
    equal(m.appendTelegramUserId('11, 22', 22), '11, 22');
    const draft = { remote: { telegramToken: 'typed', clearTelegramToken: false } };
    equal(m.setClearTelegramToken(draft, true), { remote: { telegramToken: '', clearTelegramToken: true } });
    equal(m.setClearTelegramToken(draft, false), draft);
  });

  await entry('./components/settings/tabs/childProviderPolicy', m => {
    const policy = { allowedChildProviders: ['claude', 'codex'], defaultChildProvider: 'claude', permitModelProviderHints: true, maxDepth: 2 };
    equal(m.toggleAllowedChild(policy, 'claude'), { ...policy, allowedChildProviders: ['codex'], defaultChildProvider: null });
    equal(m.toggleAllowedChild({ ...policy, allowedChildProviders: [], defaultChildProvider: null }, 'claude').allowedChildProviders, ['claude']);
    equal(m.toggleAllowedChild(policy, 'not-a-provider'), null);
    equal(m.withDefaultChild({ ...policy, defaultChildProvider: null }, 'claude'), policy);
    equal(m.withDefaultChild(policy, ''), { ...policy, defaultChildProvider: null });
    equal(m.withDefaultChild({ ...policy, allowedChildProviders: [] }, 'claude'), null);
    equal([0, 3, 9].map(depth => m.withMaxDepth(policy, depth).maxDepth), [1, 3, 4]);
    equal([m.MAX_DEPTH_MIN, m.MAX_DEPTH_MAX], [1, 4]);
    equal(m.defaultChildPolicy().allowedChildProviders, []);
  });

  await entry('./components/settings/tabs/models/orderModels', m => {
    const a = { provider: 'p', modelSlug: 'a' };
    const b = { provider: 'p', modelSlug: 'b' };
    const c = { provider: 'q', modelSlug: 'a' };
    equal(m.orderModels([a, b, { ...a }, c], model => model.modelSlug === 'b'), [b, a, c]);
    equal(m.orderModels([], () => false), []);
  });

  await entry('./components/settings/tabs/skills/skillViews', m => {
    const skill = { slug: 'lint', name: 'Lint', description: 'Checks style', trigger: 'on save', tags: ['quality'], path: 'skills/lint' };
    const other = { ...skill, slug: 'ship', name: 'Ship', description: 'Releases', tags: [], path: 'skills/ship' };
    equal(m.filterSkills([skill, other], '  QUALITY '), [skill]);
    equal(m.filterSkills([skill, other], '  '), [skill, other]);
    equal(['read', 'save', 'toggle', 'delete', 'install'].map(verb => m.isSkillPending(`${verb}:lint`, 'lint')), [true, true, true, true, false]);
    const proposal = { id: 'p1', slug: 'lint' };
    const view = m.selectSkillGovernance({ skills: [skill, other], selectedSlug: 'lint', selectedContent: 'body', governance: { proposals: [proposal], versions: [], benchmarkVerdicts: [] }, selectedProposalId: null });
    equal([view.selected, view.selectedProposal, view.installedSkill, view.installedContent], [skill, proposal, skill, 'body']);
    const verdicts = [{ proposalId: 'p1', n: 1 }, { proposalId: 'p2', n: 2 }, { proposalId: 'p1', n: 3 }];
    const facts = m.proposalFacts(proposal, verdicts, [{ proposalId: 'p2' }], 'proposal:benchmark:p1');
    equal([facts.proposalVerdicts.length, facts.latestVerdict.n, facts.proposalVersions, facts.pendingProposal], [2, 3, [], true]);
    equal(m.latestVerdictFor(verdicts, 'p1'), verdicts[2]);
    equal(m.latestVerdictFor(verdicts, 'none'), null);
    equal(m.selectTrainingRun([{ id: 'r1' }, { id: 'r2' }], 'r2', 'training:execute:r2'),
      { selectedRun: { id: 'r2' }, executePending: true, proposePending: false, createPending: false });
    equal(m.selectTrainingRun([], null, 'training:create'),
      { selectedRun: null, executePending: false, proposePending: false, createPending: true });
    const run = { candidates: [{ accepted: true }, { accepted: false }], pendingCandidateProposals: ['x', 'y'] };
    equal(m.trainingRunFacts(run), { latestCandidate: { accepted: false }, latestProposal: 'y', acceptedCount: 1 });
    equal(m.trainingRunTotals([run, { candidates: [{ accepted: true }] }]), { accepted: 2, rejected: 1 });
    equal(m.skillEffectsText({ disableModelInvocation: true, effects: { executionMode: 'fork', allowedTools: ['Read', 'Grep'], disallowedTools: [] } }), 'user-only · mode fork · allow Read,Grep');
    equal(m.skillEffectsText({ disableModelInvocation: false }), '');
    equal(m.proposalCounts([{ status: 'active' }, { status: 'benchmarked' }, { status: 'active' }, { status: 'draft' }]), { benchmarked: 1, active: 2 });
    equal(m.canReviewSkillDraft({ sourceUrl: 'https://example.com/s', content: '# s' }, null), true);
    equal(m.canReviewSkillDraft({ sourceUrl: 'https://example.com/s', content: '  ' }, null), false);
    equal(m.canReviewSkillDraft({ sourceUrl: 'https://example.com/s', content: '# s' }, 'install:provenance'), false);
  });

  await entry('./components/settings/tabs/plugins/pluginFacts', m => {
    equal(m.pluginCounts([{ enabled: true }, { enabled: false }]), { installed: 2, enabled: 1 });
    const plugin = {
      providesTools: ['read', 'write'], providesCommands: ['go'],
      tools: { read: { description: 'Reads', readOnly: true } }, commands: { go: { usage: '/go' } },
      prompts: [{ body: 'Do it' }, { body: '  ' }],
      sandbox: { timeoutMs: 60000, inheritEnv: true, allowedEnv: ['HOME'] },
    };
    const facts = {
      contributionCount: 3, describedTools: 1, readOnlyTools: 1, describedCommands: 1, promptCount: 1,
      restricted: true, metadataOnly: false, allowAbsoluteEntry: false, timeoutMs: 15000, inheritsEnv: false,
      allowedEnvCount: 1, deniedEnvCount: 0, stripsNetworkEnv: true,
    };
    equal(m.pluginFacts(plugin), facts);
    equal(m.pluginFacts({ ...plugin, sandbox: { ...plugin.sandbox, isolation: 'metadataOnly' } }),
      { ...facts, restricted: false, metadataOnly: true, timeoutMs: 60000, inheritsEnv: true, stripsNetworkEnv: false });
  });

  await entry('./hooks/roleModels', m => {
    equal(m.plainRoleName('code_review-lead'), 'Code review lead');
    const choices = m.roleModelChoices([{ provider: 'p', modelSlug: 'm1', displayName: 'Model One' }], { unavailable: id => `${id} unavailable`, notChosen: 'Not chosen' });
    equal(choices.options.map(option => option.label), ['Model One · p']);
    equal(choices.withCurrent(null).map(option => option.label), ['Not chosen', 'Model One · p']);
    const [current] = choices.models.values();
    equal(choices.withCurrent(current.selection), choices.options);
    equal(choices.withCurrent({ ...current.selection, modelId: 'gone' })[0].label, 'gone unavailable');
    const agents = [{ id: 'lead' }, { id: 'a' }, { id: 'b' }, { id: 'c' }];
    equal(m.splitRoleAgents(agents, ['b', 'a', 'missing'], 'lead'), { main: [{ id: 'b' }, { id: 'a' }], others: [{ id: 'c' }] });
    equal(m.withRoleSelection({ roleSelections: null }, 'a', null), { roleSelections: { a: null } });
  });

  await entry('./components/settings/keyboard/shortcutOverrides', m => {
    const names = { storageKey: m.SHORTCUT_OVERRIDES_STORAGE_KEY, changedEvent: m.SHORTCUT_OVERRIDES_CHANGED_EVENT };
    const fallback = { open: 'mod+o' };
    equal(m.readShortcutOverrides(fallback), fallback);
    equal(m.readShortcutOverrides(), {});
    m.configureShortcutOverrides({ storageKey: 'consumer.keys', changedEvent: 'consumer:keys' });
    equal([m.SHORTCUT_OVERRIDES_STORAGE_KEY, m.SHORTCUT_OVERRIDES_CHANGED_EVENT], ['consumer.keys', 'consumer:keys']);
    // Without a browser there is nowhere to save: writing must not throw, reading gives the fallback.
    m.writeShortcutOverrides({ open: 'mod+p' });
    equal([m.keymapStore.load(), m.readShortcutOverrides(fallback)], [{}, fallback]);
    m.configureShortcutOverrides(names);
  });

  await entry('./components/settings/keyboard/shortcutRecording', m => {
    const press = (key, extra) => ({ key, code: '', altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, isComposing: false, repeat: false, ...extra });
    const start = { chords: [], livePreview: null, settled: false };
    equal([m.MAX_SHORTCUT_KEY_COUNT, m.SECOND_CHORD_TIMEOUT_MS, m.MODIFIER_KEYS.has('meta')], [3, 3000, true]);
    equal(m.getPhysicalKeyCount(press('k', { ctrlKey: true, shiftKey: true }), true), 3);
    equal(m.keyboardEventToCombo(press('K', { ctrlKey: true, shiftKey: true })), 'mod+shift+k');
    equal(m.keyboardEventToCombo(press('Shift', { shiftKey: true })), null);
    equal(m.keyboardEventToCombo(press('k', { ctrlKey: true, shiftKey: true, altKey: true })), null);
    equal(m.getModifierPreview(press('Shift', { metaKey: true, shiftKey: true })), 'mod+shift');
    const one = m.updateShortcutRecordingState(start, press('k', { ctrlKey: true }), 'keydown');
    equal(one, { chords: ['mod+k'], livePreview: null, settled: false });
    const two = m.updateShortcutRecordingState(one, press('s', { ctrlKey: true }), 'keydown');
    equal(two, { chords: ['mod+k', 'mod+s'], livePreview: null, settled: true });
    equal(m.updateShortcutRecordingState(two, press('p', { ctrlKey: true }), 'keydown').chords, ['mod+p']);
    equal(m.updateShortcutRecordingState(two, press('Backspace'), 'keydown'), one);
    equal(m.updateShortcutRecordingState(one, press('s', { repeat: true }), 'keydown'), one);
    equal(m.settleShortcutRecordingState(one), { ...one, settled: true });
    equal(m.settleShortcutRecordingState(start), start);
    equal([true, false].map(customizable => m.isCustomizableConflict({ action: { customizable } })), [true, false]);
  });

  await entry('./components/settings/marketplace/mcpDiscover', m => {
    const remote = { remotes: [{ url: 'https://example.com/mcp' }], packages: [] };
    const local = { remotes: [], packages: [{ registryType: 'npm', identifier: '@example/server' }] };
    equal([m.transport(remote), m.transport(local)], ['http', 'stdio']);
    equal([m.transportLabel(remote), m.transportLabel(local), m.transportLabel({ remotes: [], packages: [] })], ['HTTP', 'npm', 'stdio']);
    equal(m.codexKey('io.example/My Server!'), 'io-example-My-Server');
    equal(m.isInstalled(remote, [{ url: 'https://example.com/mcp' }], 'claude'), true);
    equal(m.isInstalled(remote, [{ url: 'https://example.com/mcp' }], 'codex'), false);
    equal(m.isInstalled(local, [{ agent: 'codex', args: ['-y', '@example/server@1.0.0'] }], 'codex'), true);
    equal(m.isInstalled({ remotes: [], packages: [] }, [{ args: ['x'] }], 'claude'), false);
  });

  await entry('./components/settings/marketplace/skillInstall', m => {
    equal([999, 1500, 25000, 2500000].map(m.installCount), ['999', '1.5k', '25k', '2.5m']);
    equal(m.hasInstalledSkill(['my-skill'], 'org/My:Skill'), true);
    equal(m.hasInstalledSkill(new Set(['my-skill']), 'other'), false);
    equal(m.skillRowState({ id: 'row', skillId: 'my-skill' }, ['my-skill'], 'row'), { installed: true, valid: true, pending: true });
    equal(m.skillRowState({ id: 'row', skillId: '!!!' }, [], null), { installed: false, valid: false, pending: false });
  });

  await entry('./components/settings/tabs/execution/drafts', m => {
    const backend = { resourceLimits: { cpu: 2, memoryMb: 512, diskMb: null } };
    const draft = { cpu: '2', memoryMb: '512', diskMb: '' };
    equal(m.resourceLimitsDraft(backend), draft);
    equal(m.initialResourceDraft(backend), draft);
    equal([m.formatLimitInput(4), m.formatLimitInput(null), m.formatLimitInput()], ['4', '', '']);
    equal([draft, { ...draft, cpu: '0' }, { ...draft, cpu: '1.5' }, { ...draft, diskMb: 'lots' }].map(m.resourceDraftValid), [true, false, false, false]);
    equal(m.parseResourceLimitsDraft(draft), { cpu: 2, memoryMb: 512, diskMb: null });
    equal([m.parseOptionalPositiveInt(' 8 '), m.parseOptionalPositiveInt('  ')], [8, null]);
    const empty = m.emptyNetworkProfileDraft();
    equal([empty.defaultMode, empty.allowHosts, empty.allowPrivateNetworks, empty.denyPrivateNetworks], ['deny', '', false, true]);
    const profile = { id: 'n', name: 'N', default: 'deny', allowHosts: ['a.example', 'b.example'], allowPrivateNetworks: false, denyPrivateNetworks: true };
    equal(m.networkProfileDraftFrom(profile), { id: 'n', name: 'N', defaultMode: 'deny', allowHosts: 'a.example\nb.example', allowPrivateNetworks: false, denyPrivateNetworks: true });
    equal(m.splitNetworkProfileHosts(' a.example,\n\nb.example , '), ['a.example', 'b.example']);
  });

  await entry('./components/settings/tabs/models/smokeCandidate', m => {
    const catalog = { recommendations: [{ modelSlug: ' ' }, { modelSlug: 'suggested' }] };
    equal(m.localModelSmokeCandidate({ models: ['', 'present'] }, catalog), 'present');
    equal(m.localModelSmokeCandidate({ models: [] }, catalog), 'suggested');
    equal(m.localModelSmokeCandidate(null, null), undefined);
  });

  return { rules, cases };
}

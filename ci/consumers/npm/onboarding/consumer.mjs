import { validateInstalledArtifact, fixtureEntry } from './provenance.mjs';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, realpathSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const result = { recipeId: 'onboarding-react-memory-mount', schemaVersion: 1, ok: false, host: { platform: process.platform, arch: process.arch, node: process.version }, artifact: null, scenarios: [], errors: [], nativeHostQualified: false };
const failure = error => ({ name: error?.name ?? 'Error', message: String(error?.message ?? error), stack: error?.stack ?? null });
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };
let dom, cleanup;
try {
  const archive = path.resolve(required('RIGHTKIT_CONSUMER_ARTIFACT'));
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert(['packed', 'fetched'].includes(resolution));
  assert.match(sha256, /^[a-f0-9]{64}$/);
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/onboarding', rootResolvedUrl: import.meta.resolve('@rightkit/onboarding'), entries: { '@rightkit/onboarding': import.meta.resolve('@rightkit/onboarding') } });
  result.artifact = provenance.artifact;
  const { JSDOM } = await import(fixtureEntry(import.meta.url, import.meta.resolve('jsdom')));
  dom = new JSDOM('<!doctype html><html><body></body></html>', { url: 'https://consumer.invalid/', pretendToBeVisual: true });
  for (const key of ['window', 'document', 'navigator', 'HTMLElement', 'Element', 'Node', 'MutationObserver', 'getComputedStyle']) {
    Object.defineProperty(globalThis, key, { configurable: true, writable: true, value: key === 'getComputedStyle' ? dom.window.getComputedStyle.bind(dom.window) : dom.window[key] });
  }
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  const React = await import(fixtureEntry(import.meta.url, import.meta.resolve('react')));
  const testing = await import(fixtureEntry(import.meta.url, import.meta.resolve('@testing-library/react')));
  const { act, render, renderHook, screen, waitFor } = testing;
  cleanup = testing.cleanup;
  const userEvent = (await import(fixtureEntry(import.meta.url, import.meta.resolve('@testing-library/user-event')))).default;
  const { Onboarding, onboardingStateKey, createLegalContract, legalReceiptCurrent, useLegalReceiptGate } = await import(provenance.entries['@rightkit/onboarding']);
  const KEY = typeof onboardingStateKey === 'function' ? onboardingStateKey() : onboardingStateKey;
  assert.equal(KEY, 'onboarding.state');
  const theme = { bg: '#fff', surface: '#fff', border: '#ddd', text: '#000', muted: '#666', accent: '#70c', accentContrast: '#fff', fontDisplay: 'system-ui', fontBody: 'system-ui' };
  const legal = { appName: 'ConsumerRight', trustLine: 'Consumer fixture.', documents: [{ title: 'Terms', url: 'https://consumer.invalid/terms' }], agreementStatement: 'I agree.', theme };
  const documents = [{ id: 'terms', role: 'eula', version: '1', sha256: 'a'.repeat(64), treatment: 'agree', material: true }];
  const record = hash => ({ version: 'v1', documentsHash: hash, acceptedAt: '2026-10-20T08:30:00.000Z', eligibilityBasis: 'individual' });
  function memory(initial = {}) {
    const values = structuredClone(initial);
    let revision = 1, failNext = false;
    return { values, failNext: () => { failNext = true; }, backend: {
      load: async () => ({ values: structuredClone(values), revision }),
      patch: async (patch, expectedRevision) => {
        if (failNext) { failNext = false; throw new Error('fixture settings save failed'); }
        if (expectedRevision !== undefined) assert.equal(expectedRevision, revision);
        Object.assign(values, structuredClone(patch));
        return { values: structuredClone(values), revision: ++revision };
      },
    } };
  }
  function receipt(initial = null, failFirst = false) {
    let stored = initial;
    const requests = [];
    return { requests, get stored() { return stored; }, port: {
      read: async () => stored,
      create: async request => {
        requests.push(structuredClone(request));
        assert(!('acceptedAt' in request), 'renderer must not supply receipt time');
        assert.equal(request.surface, 'first_run');
        assert.deepEqual(request.documents, documents);
        if (failFirst && requests.length === 1) throw new Error('fixture assent save failed');
        stored = { ...record(request.documentsHash), version: request.version, eligibilityBasis: request.eligibilityBasis };
        return stored;
      },
      write: async () => { throw new Error('create must take precedence over legacy write'); },
    } };
  }
  const step = (id, extra = {}) => ({ id, label: id.toUpperCase(), title: `Step ${id}`, render: () => React.createElement('p', null, `${id} body`), ...extra });
  function mount(layout, settings, extra = {}) {
    const completed = [], skipped = [];
    render(React.createElement(Onboarding, { layout, settings: settings.backend, legal, requiredVersion: 'v1', requiredDocumentsHash: 'sha256:new', receiptDocuments: documents, steps: [step('a'), step('b', { skippable: true }), step('c')], onComplete: value => completed.push(value), onSkip: () => skipped.push(true), ...extra }));
    return { completed, skipped };
  }
  async function agree(user) {
    await user.click((await screen.findAllByRole('radio'))[0]);
    await user.click(screen.getByRole('checkbox'));
    await user.click(screen.getByRole('button', { name: /agree/i }));
  }
  async function run(name, layout, operation) {
    const entry = { name, layout, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(userEvent.setup()); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
    finally { cleanup(); }
  }
  for (const layout of ['window', 'contained']) {
    await run('first-run-failed-assent-settings-retry-navigation-finish', layout, async user => {
      const settings = memory(), native = receipt(null, true);
      const callbacks = mount(layout, settings, { legalReceipt: native.port });
      const gate = await screen.findByTestId('onboarding-legal');
      assert.equal(gate.dataset.variant, 'first-run');
      assert.equal(gate.classList.contains('rk-onboarding--contained'), layout === 'contained');
      await agree(user);
      await screen.findByRole('alert');
      assert.equal(screen.queryByText('a body'), null);
      assert.equal(settings.values[KEY], undefined);
      assert.equal(native.stored, null);
      assert.equal(callbacks.completed.length, 0);
      // Next retry saves receipt but settings rejects; gate must remain closed again.
      settings.failNext();
      await user.click(screen.getByRole('button', { name: /agree/i }));
      await screen.findByRole('alert');
      assert.equal(screen.queryByText('a body'), null);
      assert.equal(settings.values[KEY], undefined);
      await user.click(screen.getByRole('button', { name: /agree/i }));
      await screen.findByText('a body');
      assert.equal(native.requests.length, 2, 'settings-only retry must reuse created receipt');
      assert.deepEqual(settings.values[KEY].legalAcceptance, record('sha256:new'));
      assert.equal(screen.getByTestId('onboarding').classList.contains('rk-onboarding--contained'), layout === 'contained');
      await user.click(screen.getByRole('button', { name: 'Continue' }));
      await screen.findByText('b body');
      await user.click(screen.getByRole('button', { name: 'Back' }));
      await screen.findByText('a body');
      assert.equal(settings.values[KEY].currentStep, 1);
      await user.click(screen.getByRole('button', { name: 'Continue' }));
      await screen.findByText('b body');
      await user.click(screen.getByRole('button', { name: 'Skip', exact: true }));
      await screen.findByText('c body');
      await user.click(screen.getByRole('button', { name: 'Finish setup' }));
      await waitFor(() => assert.equal(callbacks.completed.length, 1));
      assert.deepEqual(callbacks.completed[0], { completed: ['legal', 'a', 'c'], skipped: ['b'], steps: {} });
      assert.equal(callbacks.skipped.length, 0);
      return { receiptCreateCalls: native.requests.length, declaration: native.requests.at(-1), state: settings.values[KEY], completion: callbacks.completed[0] };
    });
    await run('bare-legacy-flag-refused', layout, async () => {
      const settings = memory({ [KEY]: { version: 1, currentStep: 1, completed: ['legal'], skipped: false, legalAccepted: true } });
      const callbacks = mount(layout, settings);
      assert.equal((await screen.findByTestId('onboarding-legal')).dataset.variant, 're-acceptance');
      assert.equal(screen.queryByText('a body'), null);
      assert.equal(callbacks.completed.length, 0);
      return { gate: 're-acceptance', advanced: false };
    });
    await run('digest-change-reacceptance', layout, async user => {
      const settings = memory({ [KEY]: { version: 1, currentStep: 1, completed: ['legal'], skipped: false, legalAccepted: true, legalAcceptance: record('sha256:old') } });
      const native = receipt(record('sha256:old'));
      mount(layout, settings, { legalReceipt: native.port });
      assert.equal((await screen.findByTestId('onboarding-legal')).dataset.variant, 're-acceptance');
      assert.equal(screen.queryByText('a body'), null);
      await agree(user);
      await screen.findByText('a body');
      assert.equal(native.requests.length, 1);
      assert.deepEqual(settings.values[KEY].legalAcceptance, record('sha256:new'));
      return { oldDigest: 'sha256:old', accepted: native.stored, declaration: native.requests[0] };
    });
    await run('set-up-later-persists-before-callback', layout, async user => {
      const settings = memory({ [KEY]: { version: 1, currentStep: 1, completed: ['legal'], skipped: false, legalAccepted: true, legalAcceptance: record('sha256:new') } });
      let skips = 0, completes = 0;
      mount(layout, settings, { onSkip: () => { assert.equal(settings.values[KEY].skipped, true); skips++; }, onComplete: () => { completes++; } });
      await user.click(await screen.findByRole('button', { name: 'Set up later' }));
      await waitFor(() => assert.equal(skips, 1));
      assert.equal(completes, 0);
      return { skips, completes, state: settings.values[KEY] };
    });
  }
  // Non-ASCII text, CRLF and a trailing newline: the digest is of the file's bytes, not of a re-serialised object.
  const manifest = '{\r\n  "acceptanceVersion": "v2",\r\n  "documents": [\r\n    { "id": "a", "role": "license", "title": "Licence — terms", "version": "1.0", "sha256": "aa", "publicUrl": "https://consumer.invalid/a", "treatment": "agree", "material": true, "path": "A.md" }\r\n  ]\r\n}\n';
  const digest = text => createHash('sha256').update(text, 'utf8').digest('hex');
  const current = { version: 'v2', documentsHash: digest('license|a|1.0|aa'), acceptedAt: '2026-01-02T03:04:05.006Z', eligibilityBasis: 'individual' };
  const contract = await createLegalContract(manifest);
  const deferred = () => { let resolve; const promise = new Promise(done => { resolve = done; }); return { promise, resolve }; };
  function mountGate(initialProps) {
    const seen = [];
    const view = renderHook(props => {
      // New port and onError objects on every render, which the hook allows.
      const gate = useLegalReceiptGate({ port: { read: () => props.read() }, contract: props.contract, onError: error => props.onError?.(error) });
      seen.push({ documentsHash: props.contract.documentsHash, status: gate.status, acceptedAt: gate.acceptedAt });
      return gate;
    }, { initialProps });
    const state = () => ({ status: view.result.current.status, acceptedAt: view.result.current.acceptedAt });
    return { ...view, seen, state, settled: status => waitFor(() => assert.equal(view.result.current.status, status)) };
  }
  const closed = { status: 'required', acceptedAt: null };
  const open = { status: 'accepted', acceptedAt: current.acceptedAt };
  await run('legal-contract-digest-and-rejections', null, async () => {
    assert.equal(contract.version, 'v2');
    assert.equal(contract.documentsHash, digest('license|a|1.0|aa'));
    // New third-party notices and a new file layout keep the agreement; a changed agreement does not.
    const notices = JSON.parse(manifest);
    notices.documents.push({ id: 'n', role: 'third_party_notices', title: 'Notices', version: '9', sha256: 'bb', publicUrl: 'https://consumer.invalid/n', treatment: 'notice', material: false });
    assert.equal((await createLegalContract(JSON.stringify(notices))).documentsHash, contract.documentsHash);
    assert.deepEqual(contract.links, [{ title: 'Licence — terms', url: 'https://consumer.invalid/a' }]);
    assert.deepEqual(contract.documents, [{ id: 'a', role: 'license', title: 'Licence — terms', url: 'https://consumer.invalid/a', version: '1.0', sha256: 'aa', treatment: 'agree', material: true }]);
    assert.equal(contract.isCurrent(current), true);
    const refused = [null, { record: current, current: false }, { ...current, version: 'v1' }, { ...current, documentsHash: '0'.repeat(64) }, { ...current, acceptedAt: 'yesterday' }, { ...current, eligibilityBasis: undefined }];
    for (const value of refused) assert.equal(legalReceiptCurrent(value, contract), false, JSON.stringify(value));
    const rejected = [
      ['', { name: 'SyntaxError' }],
      ['null', /no acceptance version/],
      ['{}', /no acceptance version/],
      ['{"acceptanceVersion":"v2","documents":[]}', /no documents/],
      ['{"acceptanceVersion":"v2","documents":[{"publicUrl":"https://consumer.invalid/a"}]}', /no document title/],
      ['{"acceptanceVersion":"v2","documents":[{"title":"A"}]}', /no document URL/],
    ];
    for (const [text, expected] of rejected) await assert.rejects(createLegalContract(text), expected, text);
    return { documentsHash: contract.documentsHash, refused: refused.length, rejected: rejected.length };
  });
  await run('legal-gate-current-receipt', null, async () => {
    const view = mountGate({ contract, read: async () => current });
    assert.equal(view.seen[0].status, 'checking');
    await view.settled('accepted');
    assert.deepEqual(view.state(), open);
    return view.state();
  });
  await run('legal-gate-historical-receipt', null, async () => {
    const view = mountGate({ contract, read: async () => ({ record: current, current: false }) });
    await view.settled('required');
    assert.deepEqual(view.state(), closed);
    assert(view.seen.every(entry => entry.status !== 'accepted'));
    return view.state();
  });
  await run('legal-gate-failed-read-throwing-on-error', null, async () => {
    const thrown = new Error('fixture receipt read failed'), reported = [];
    const view = mountGate({ contract, read: async () => { throw thrown; }, onError: error => { reported.push(error); throw new Error('fixture report failed'); } });
    await view.settled('required');
    assert.deepEqual(view.state(), closed);
    assert.deepEqual(reported, [thrown]);
    await act(() => view.result.current.refresh()); // resolves although onError throws
    assert.deepEqual(view.state(), closed);
    assert.equal(reported.length, 2);
    assert(view.seen.every(entry => entry.status !== 'accepted'));
    return { ...view.state(), reported: reported.length };
  });
  await run('legal-gate-accept', null, async () => {
    const view = mountGate({ contract, read: async () => null });
    await view.settled('required');
    act(() => view.result.current.accept({ ...current, version: 'v1' }));
    assert.deepEqual(view.state(), closed);
    const slow = deferred();
    view.rerender({ contract, read: () => slow.promise });
    let pending;
    act(() => { pending = view.result.current.refresh(); });
    act(() => view.result.current.accept(current));
    assert.deepEqual(view.state(), open);
    await act(async () => { slow.resolve(null); await pending; });
    assert.deepEqual(view.state(), open, 'an older read must not override a later acceptance');
    return view.state();
  });
  await run('legal-gate-contract-change', null, async () => {
    const changed = await createLegalContract(manifest.replace('"sha256": "aa"', '"sha256": "cc"'));
    assert.equal(changed.documentsHash, digest('license|a|1.0|cc'));
    assert.notEqual(changed.documentsHash, contract.documentsHash);
    let reads = 0;
    const read = async () => { reads++; return current; };
    const view = mountGate({ contract, read });
    await view.settled('accepted');
    view.rerender({ contract, read });
    assert.equal(reads, 1, 'new port objects alone must not read again');
    const stale = deferred(), next = deferred();
    view.rerender({ contract, read: () => stale.promise });
    let pending;
    act(() => { pending = view.result.current.refresh(); });
    view.rerender({ contract: changed, read: () => next.promise });
    assert.deepEqual(view.state(), { status: 'checking', acceptedAt: null });
    await act(async () => { stale.resolve(current); await pending; });
    assert.deepEqual(view.state(), { status: 'checking', acceptedAt: null });
    await act(async () => { next.resolve(current); await next.promise; });
    await view.settled('required');
    assert(view.seen.filter(entry => entry.documentsHash === changed.documentsHash).every(entry => entry.status !== 'accepted'));
    act(() => view.result.current.accept({ ...current, documentsHash: changed.documentsHash }));
    assert.deepEqual(view.state(), open);
    return { oldDigest: contract.documentsHash, newDigest: changed.documentsHash };
  });
  assert.equal(result.scenarios.length, 14);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
} finally {
  cleanup?.();
  dom?.window.close();
}
process.stdout.write(`${JSON.stringify(result)}\n`);

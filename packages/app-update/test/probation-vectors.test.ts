import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { createNativeBootProbation, type NativeUpdateTransport } from '../src/native/index.js';
import { createBootProbation, type BootProbationRecord } from '../src/probation.js';

// The same steps the native owner runs (crates/rightkit-app-update/tests/boot_probation_vectors.rs).
interface Step {
  begin?: { from: string; to: string; installPath?: string };
  refused?: true;
  boot?: string;
  expect?: { kind: string };
  record?: BootProbationRecord;
  healthy?: true;
  stored?: BootProbationRecord | null;
}
const vectors = JSON.parse(
  readFileSync(new URL('../../../crates/rightkit-app-update/tests/boot_probation_vectors.json', import.meta.url), 'utf8'),
) as Array<{ name: string; maxBootAttempts: number; steps: Step[] }>;

describe('boot probation vectors shared with the native owner', () => {
  it.each(vectors)('$name', async ({ maxBootAttempts, steps }) => {
    let held: BootProbationRecord | null = null;
    const probation = createBootProbation({
      maxBootAttempts,
      storage: { read: () => held, write: (next) => { held = next; }, clear: () => { held = null; } },
    });
    for (const step of steps) {
      if (step.begin) {
        const begun = probation.begin(step.begin.from, step.begin.to, { installPath: step.begin.installPath });
        if (step.refused) await expect(begun).rejects.toThrow();
        else await begun;
      } else if (step.boot !== undefined) {
        const decision = await probation.evaluateBoot(step.boot);
        const kind = step.expect?.kind === 'reinstallRequired' ? { kind: 'reinstall_required', guidance: 'reinstall' } : {};
        expect(decision).toEqual({ ...step.expect, ...kind });
      } else if (step.record) {
        held = step.record;
      } else if (step.healthy) {
        await probation.acknowledgeHealthy();
      } else {
        expect(held).toEqual(step.stored);
      }
    }
  });
});

describe('the native bridge', () => {
  const bridge = (answer: unknown) => createNativeBootProbation({
    invoke: (async () => answer) as NativeUpdateTransport['invoke'],
    listen: (async () => () => undefined) as NativeUpdateTransport['listen'],
  });
  const failure = { kind: 'reinstallRequired', failedVersion: '1.1.0', fromVersion: '1.0.0', bootAttempts: 3, guidance: 'reinstall' };

  it('passes on the last stage of a failed start', async () => {
    expect(await bridge({ ...failure, lastStage: 'engine' }).evaluateBoot('1.1.0')).toEqual({
      ...failure, kind: 'reinstall_required', lastStage: 'engine',
    });
  });
  it('answers without a stage when none was reported', async () => {
    expect(await bridge(failure).evaluateBoot('1.1.0')).toEqual({ ...failure, kind: 'reinstall_required' });
  });
});

import test from 'node:test';
import { startHarness } from './harness.mjs';
import { assertV2RestartContract } from './v2-restart-contract.mjs';

test('v2 restarts preserve exact opaque replay, cursors, and account/app isolation', async (t) => {
  const host = await startHarness(t, { realClock: true });
  await assertV2RestartContract(host);
});

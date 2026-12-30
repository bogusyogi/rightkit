// The order that turns passkey (PRF) unlock on: validate the master password, create the passkey, take a real PRF
// output, seal, then take a SECOND fresh output. Nothing is stored unless the second one opens what the first sealed, and
// any failure ends the worker's passkey session.

import { VaultCallError, type VaultClient } from "../client.js";
import type { EnrollClient } from "./client.js";
import { EnrollError, isEnrollErrorCode } from "./errors.js";
import type { PrfCreateOptions } from "./protocol.js";
import { assertPrf, createPrfCredential } from "./webauthn.js";

export interface PrfEnrollment {
  readonly client: Pick<EnrollClient, "call">;
  readonly password: string;
  /** The worker accepted the master password: the caller drops its copies here. */
  readonly accepted?: () => void;
  readonly create?: typeof createPrfCredential;
  readonly assert?: typeof assertPrf;
}

export async function enrollPrf(steps: PrfEnrollment): Promise<void> {
  const { client } = steps;
  await ceremonies(steps, {
    begin: async () => {
      const options = await client.call("prf_begin", { password: steps.password });
      steps.accepted?.();
      return options;
    },
    register: (credentialId, output) => client.call("prf_register", { credentialId, output }, [output]),
    verify: (output) => client.call("prf_verify", { output }, [output]),
    abort: () => client.call("prf_abort", {}),
  });
}

export interface PrfUnlockedEnrollment {
  /** The open vault's worker: the session, or the vault client. */
  readonly client: Pick<VaultClient, "call">;
  readonly create?: typeof createPrfCredential;
  readonly assert?: typeof assertPrf;
}

/**
 * `enrollPrf` from the open vault, without the password. Once, just after the password opened it: otherwise a
 * `VaultCallError` `password_required`, and the app asks for the password and calls `enrollPrf`. Every step's other
 * enrollment refusals are `EnrollError`s, as `enrollPrf`'s are worded.
 */
export async function enrollPrfUnlocked(steps: PrfUnlockedEnrollment): Promise<void> {
  const { client } = steps;
  // Empty until a start is made, and no start is named that: an abort then ends nothing.
  let run = "";
  try {
    await ceremonies(steps, {
      begin: async () => {
        const started = await client.call("prf_begin", {});
        run = started.run;
        return started;
      },
      register: (credentialId, output) => client.call("prf_register", { run, credentialId, output }, [output]),
      verify: (output) => client.call("prf_verify", { run, output }, [output]),
      abort: () => client.call("prf_abort", { run }),
    });
  } catch (error) {
    if (error instanceof VaultCallError && isEnrollErrorCode(error.code)) throw new EnrollError(error.code);
    throw error;
  }
}

interface Steps {
  begin(): Promise<PrfCreateOptions>;
  register(credentialId: string, output: Uint8Array): Promise<unknown>;
  verify(output: Uint8Array): Promise<unknown>;
  abort(): Promise<unknown>;
}

async function ceremonies(
  { create = createPrfCredential, assert = assertPrf }: Pick<PrfEnrollment, "create" | "assert">,
  worker: Steps,
): Promise<void> {
  try {
    const options = await worker.begin();
    const { credentialId } = await create(options);
    const first = await assert(credentialId, options.prfSalt);
    await worker.register(credentialId, first);
    const second = await assert(credentialId, options.prfSalt);
    await worker.verify(second);
  } catch (error) {
    await worker.abort().catch(() => undefined);
    throw error;
  }
}

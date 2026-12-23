// The order that turns passkey (PRF) unlock on: validate the password and Secret Key, create the passkey, take a real PRF
// output, seal, then take a SECOND fresh output. Nothing is stored unless the second one opens what the first sealed, and
// any failure ends the worker's passkey session.

import type { EnrollClient } from "./client.js";
import { assertPrf, createPrfCredential } from "./webauthn.js";

export interface PrfEnrollment {
  readonly client: Pick<EnrollClient, "call">;
  readonly password: string;
  readonly secretKey: string;
  /** The worker accepted the password and Secret Key: the caller drops its copies here. */
  readonly accepted?: () => void;
  readonly create?: typeof createPrfCredential;
  readonly assert?: typeof assertPrf;
}

export async function enrollPrf(steps: PrfEnrollment): Promise<void> {
  const { client, create = createPrfCredential, assert = assertPrf } = steps;
  try {
    const options = await client.call("prf_begin", { password: steps.password, secretKey: steps.secretKey });
    steps.accepted?.();
    const { credentialId } = await create(options);
    const first = await assert(credentialId, options.prfSalt);
    await client.call("prf_register", { credentialId, output: first }, [first]);
    const second = await assert(credentialId, options.prfSalt);
    await client.call("prf_verify", { output: second }, [second]);
  } catch (error) {
    await client.call("prf_abort", {}).catch(() => undefined);
    throw error;
  }
}

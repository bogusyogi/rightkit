// The UI-thread order of a recovery into a browser that holds no vault. Two rules matter and both live here:
//  - `recovery.prepare` writes the new device's keys locally, so it runs once per attempt. A retry after a failed send or
//    unlock reuses the prepared entry and never prepares a second device.
//  - `recovery.finish` is repeatable, and it is bounded: a run that never reports finished stops after a fixed number of
//    steps instead of looping.
// The app owns the screens, the copy and the wording of each stop.

/** The entry the vault prepared and the server must receive. */
export interface PreparedEntry {
  readonly entryJson: string;
  readonly statementJson: string;
  readonly newVerifier: string;
}

/** One attempt: a prepared entry and whether the server has received it. */
interface Attempt {
  readonly entry: PreparedEntry;
  sent: boolean;
}

/** The steps of one attempt, each supplied by the app. */
export interface AttemptSteps<T> {
  /** Prepare the new device. Called only when no entry is held. */
  prepare(): Promise<PreparedEntry>;
  /** Send the entry to the server. Called only while the entry is not yet sent. */
  send(entry: PreparedEntry): Promise<void>;
  /** Unlock with the password and Secret Key. Runs after the entry is sent, on every attempt. */
  unlock(): Promise<T>;
}

/** One recovery attempt on this page. Drop it with `forget` when the password or Secret Key changes. */
export class RecoveryAttempt {
  private attempt: Attempt | undefined;

  /** A changed password or Secret Key starts a fresh attempt: the prepared entry was made from the old values. */
  forget(): void {
    this.attempt = undefined;
  }

  /** Prepare (only when none is held), send (only when not yet sent), then unlock. Resolves with what `unlock` returns. */
  async run<T>(steps: AttemptSteps<T>): Promise<T> {
    if (this.attempt === undefined) {
      const made = await steps.prepare();
      const { entryJson, statementJson, newVerifier } = made;
      this.attempt = { entry: { entryJson, statementJson, newVerifier }, sent: false };
    }
    const attempt = this.attempt;
    if (!attempt.sent) {
      await steps.send(attempt.entry);
      attempt.sent = true;
    }
    return steps.unlock();
  }
}

/** One `recovery.finish` answer. */
export interface FinishReport {
  readonly finished: boolean;
  readonly missingKeys: number;
  readonly newCode: string | null;
}

export type FinishOutcome =
  /** Some collections need another device to sync. Stops here unless the person accepts going on without them. */
  | { readonly kind: "missing"; readonly missingKeys: number }
  /** Finished: the new code is shown until the person says it is saved. */
  | { readonly kind: "newcode"; readonly newCode: string }
  /** No answer after `maxSteps` calls. The app shows its own retry wording. */
  | { readonly kind: "exhausted" };

/** The default bound on repeated `recovery.finish` calls in one run. */
export const RECOVERY_FINISH_STEPS = 20;

/**
 * Repeat `recovery.finish` until it stops at missing keys (and the person has not accepted them) or shows the new code.
 * `step` makes one call with the given `acceptMissing`.
 */
export async function finishRecovery(
  step: (acceptMissing: boolean) => Promise<FinishReport>,
  acceptMissing: boolean,
  maxSteps: number = RECOVERY_FINISH_STEPS,
): Promise<FinishOutcome> {
  for (let i = 0; i < maxSteps; i++) {
    const report = await step(acceptMissing);
    if (report.missingKeys > 0 && !acceptMissing) return { kind: "missing", missingKeys: report.missingKeys };
    if (report.finished && report.newCode) return { kind: "newcode", newCode: report.newCode };
  }
  return { kind: "exhausted" };
}

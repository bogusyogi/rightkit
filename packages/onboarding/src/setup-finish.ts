// The order in which setup is finished. Every step is the host's command.

export interface SetupFinishPort {
  /** Persists that setup is complete. A rejection stops the finish and reaches the caller. */
  saveCompletion(): Promise<unknown>;
  /** Started together after the save and not waited on by hotkey registration. Failures are ignored. */
  asides: ReadonlyArray<() => Promise<unknown>>;
  registerHotkeys(): Promise<unknown>;
  /** Puts the window away; only when the hotkeys registered. A failure is ignored. */
  park(): Promise<unknown>;
}

export async function finishSetup(port: SetupFinishPort): Promise<void> {
  await port.saveCompletion();
  const asides = Promise.allSettled(port.asides.map((start) => start()));
  const hotkeysReady = await port.registerHotkeys().then(() => true, () => false);
  await asides;
  if (hotkeysReady) await port.park().catch(() => undefined);
}

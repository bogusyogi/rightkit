export function extractComponentName(componentStack: string | null | undefined): string | null {
  if (!componentStack) return null;
  const match = componentStack.match(/\bat (\S+)/) ?? componentStack.match(/\bin (\S+)/);
  return match?.[1] ?? null;
}

/** What a crashed surface offers to copy: the host's heading, the message and the stack. */
export function crashDetails(heading: string, error: Error): string {
  return `${heading}\n${error.message}\n${error.stack ?? ""}`;
}

/** Put the crash details on the clipboard; a missing or refusing clipboard is ignored. */
export async function copyCrashDetails(heading: string, error: Error): Promise<void> {
  try {
    await navigator.clipboard?.writeText(crashDetails(heading, error));
  } catch {
    // The crash screen stays usable without a copy.
  }
}

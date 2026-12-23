export function extractComponentName(componentStack: string | null | undefined): string | null {
  if (!componentStack) return null;
  const match = componentStack.match(/\bat (\S+)/) ?? componentStack.match(/\bin (\S+)/);
  return match?.[1] ?? null;
}

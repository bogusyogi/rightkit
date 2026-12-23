/**
 * Which user message each role run belongs under: the message with the run's prompt, counting back
 * from the newest by how many later runs repeated it.
 */
export function placeRunsOnMessages<
  Run extends { prompt: string; laterSamePrompts: number },
>(runs: readonly Run[], messages: ReadonlyArray<{ id: string; $kind: string; content?: unknown }>) {
  const map = new Map<string, Run>();
  for (const run of runs) {
    const same = messages.filter(
      (message) => message.$kind === "user" && message.content === run.prompt,
    );
    const message = same[same.length - 1 - run.laterSamePrompts];
    if (message) map.set(message.id, run);
  }
  return map;
}

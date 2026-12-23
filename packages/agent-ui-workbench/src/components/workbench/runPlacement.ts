/**
 * Which user message each role run belongs under: the message with the run's prompt, counting back
 * from the newest by how many later runs repeated it.
 */
export function placeRunsOnMessages<
  Run extends { prompt: string | null; laterSamePrompts: number },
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

export function placeLatestRun<
  Run extends { prompt: string | null; laterSamePrompts: number; latest: boolean },
>(runs: readonly Run[], messages: ReadonlyArray<{ id: string; $kind: string; content?: unknown }>) {
  const byMessageId = placeRunsOnMessages<Run>(runs, messages);
  const latest = runs.find((run) => run.latest) ?? null;
  const unplaced = latest && ![...byMessageId.values()].includes(latest) ? latest : null;
  return { byMessageId, latest, unplaced };
}

export function countObservationsBySpan(observations: ReadonlyArray<{ spanId: string }>) {
  return observations.reduce<Record<string, number>>((acc, observation) => {
    acc[observation.spanId] = (acc[observation.spanId] ?? 0) + 1;
    return acc;
  }, {});
}

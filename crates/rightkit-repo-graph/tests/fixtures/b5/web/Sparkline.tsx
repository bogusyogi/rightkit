export function Sparkline(values: number[]) {
  const x = (i: number) => i * 2;
  const y = (v: number) => x(v) + 1;
  return values.map((v, i) => [x(i), y(v)]);
}

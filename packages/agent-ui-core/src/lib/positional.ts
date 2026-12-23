export interface Positioned<T> {
  position: number;
  value: T;
}

export function positional<T>(items: readonly T[]): Positioned<T>[] {
  return items.map((value, position) => ({ position, value }));
}

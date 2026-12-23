// The size of a model download for setup copy, rounded so that it does not read as exact. Imports only `react`.
import { useEffect, useRef, useState } from "react";

/** Decimal megabytes rounded to the nearest ten; the host words it ("about 480 MB"). */
export function approximateDownloadMegabytes(bytes: number): number {
  return Math.round(bytes / 10_000_000) * 10;
}

/**
 * Reads the download size once. Null while reading, when the host does not know it and when the read failed
 * (`onError` is told).
 */
export function useApproximateDownloadMegabytes(
  read: () => Promise<number | null>,
  onError?: (error: unknown) => void,
): number | null {
  const [megabytes, setMegabytes] = useState<number | null>(null);
  const port = useRef({ read, onError });
  port.current = { read, onError };
  useEffect(() => {
    let live = true;
    void port.current.read().then(
      (bytes) => {
        if (live && bytes !== null) setMegabytes(approximateDownloadMegabytes(bytes));
      },
      (error) => port.current.onError?.(error),
    );
    return () => {
      live = false;
    };
  }, []);
  return megabytes;
}

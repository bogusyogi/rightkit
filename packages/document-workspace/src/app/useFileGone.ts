import { useEffect, useState } from "react";
import { fileFingerprint } from "@rightkit/document-core/state/tauriBridge";

/** Whether the file at `path` can no longer be found or read. Null while that is being checked. */
export function useFileGone(path: string | null): boolean | null {
  const [found, setFound] = useState<{ path: string; gone: boolean } | null>(null);
  useEffect(() => {
    setFound(null);
    if (!path) return;
    let current = true;
    void fileFingerprint(path).then((fingerprint) => {
      if (current) setFound({ path, gone: fingerprint === null });
    });
    return () => {
      current = false;
    };
  }, [path]);
  return path !== null && found?.path === path ? found.gone : null;
}

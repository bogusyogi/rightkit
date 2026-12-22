import { useEffect } from "react";
import { semanticIndexStatus } from "../lib/ipc.js";
import { meaningAvailable } from "../lib/semanticStatus.js";
import { useAppStore } from "../store/index.js";

/** Reads the semantic index status on mount and whenever the search box gains or loses focus. */
export function useMeaningReady() {
  const setMeaningReady = useAppStore((s) => s.setMeaningReady);

  const searchFocused = useAppStore((s) => s.searchFocused);

  useEffect(() => {
    let cancelled = false;
    const check = () => {
      semanticIndexStatus()
        .then((s) => {
          if (!cancelled) setMeaningReady(meaningAvailable(s));
        })
        .catch(() => {
          if (!cancelled) setMeaningReady(false);
        });
    };
    check();
    return () => {
      cancelled = true;
    };
  }, [searchFocused, setMeaningReady]);
}

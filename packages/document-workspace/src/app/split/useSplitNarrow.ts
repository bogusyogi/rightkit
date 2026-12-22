import { useEffect, useState } from "react";
import { SPLIT_NARROW_BELOW_PX } from "./splitGeometry.js";

/** True while the window is narrower than SPLIT_NARROW_BELOW_PX; the split then shows only its active side. */
export function useSplitNarrow(): boolean {
  const query = `(max-width: ${SPLIT_NARROW_BELOW_PX - 0.02}px)`;
  const [narrow, setNarrow] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia(query).matches
      : false,
  );
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const media = window.matchMedia(query);
    const onChange = () => setNarrow(media.matches);
    onChange();
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, [query]);
  return narrow;
}

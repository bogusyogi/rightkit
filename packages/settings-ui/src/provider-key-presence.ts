// Whether a usable provider key is saved, read once on mount. The host decides which keys count. Imports only `react`.
import { useEffect, useRef, useState } from "react";

/**
 * `false` until the read resolves, and after a failed read. The setter lets a key panel on the same screen
 * (`useProviderKeys` `onLiveChange`) keep the value current.
 */
export function useProviderKeyPresence(read: () => Promise<boolean>): [boolean, (present: boolean) => void] {
  const [present, setPresent] = useState(false);
  const readRef = useRef(read);
  readRef.current = read;
  useEffect(() => {
    void readRef.current()
      .then(setPresent)
      .catch(() => undefined);
  }, []);
  return [present, setPresent];
}

// Navigation and settings state of a hub window: the settings read with retry and change events, and moving
// between pages, an overlay page and a settings row. Page ids, aliases and commands belong to the host.
import { useCallback, useEffect, useRef, useState } from "react";
import { useWindowCustomEvent } from "./hub-boot.js";

export interface UseHubSettingsOptions<T extends object> {
  read: () => Promise<T>;
  /** Window `CustomEvent` whose `detail` is a partial settings value. */
  changedEvent: string;
  /** Runs with the value after a successful read. */
  onLoaded: (value: T) => void;
  /** Runs with each change event's detail, after it is merged into `value`. */
  onChanged: (detail: T) => void;
  onFailed: (error: unknown) => void;
}

/** Reads on mount. `failed` is set when the read (or `onLoaded`) throws; `retry` clears it and reads again. */
export function useHubSettings<T extends object>(options: UseHubSettingsOptions<T>, initial: T) {
  const ref = useRef(options);
  ref.current = options;
  const [value, setValue] = useState<T>(initial);
  const [failed, setFailed] = useState(false);
  const load = useCallback(
    () =>
      ref.current
        .read()
        .then((loaded) => {
          setValue(loaded);
          ref.current.onLoaded(loaded);
        })
        .catch((error: unknown) => {
          ref.current.onFailed(error);
          setFailed(true);
        }),
    [],
  );
  useEffect(() => {
    void load();
  }, [load]);
  useWindowCustomEvent<T>(options.changedEvent, (detail) => {
    setValue((current) => ({ ...current, ...detail }));
    ref.current.onChanged(detail);
  });
  const retry = useCallback(() => {
    setFailed(false);
    void load();
  }, [load]);
  return { value, failed, retry };
}

export interface UseHubNavigationOptions<T extends string> {
  setTab: (tab: T, hash?: string) => void;
  overlayOpen: boolean;
  openOverlay: () => void;
  closeOverlay: () => void;
  /** The id that opens the overlay instead of showing a page. */
  overlayId: T;
  /** The page whose rows `settingId` reveals. */
  settingsTab: T;
  /** Ids that show another page, under their own hash, then reveal one row of it. */
  aliases?: Partial<Record<T, { tab: T; hash: string; revealId: string }>>;
  /** Every id the native side may navigate to. */
  validTabs: ReadonlySet<T>;
  focusPage: (tab: T) => void;
  reveal: (settingId: string, options: { focus: boolean }) => void;
}

export function useHubNavigation<T extends string>(options: UseHubNavigationOptions<T>) {
  const { setTab, overlayOpen, openOverlay, closeOverlay } = options;
  const ref = useRef(options);
  ref.current = options;
  const [revealRequest, setRevealRequest] = useState<{ id: string } | undefined>();
  const [overlayPayload, setOverlayPayload] = useState<string | undefined>();

  const navigate = useCallback(
    (next: T, settingId?: string) => {
      const { overlayId, settingsTab, aliases, focusPage, reveal } = ref.current;
      if (next === overlayId) {
        setRevealRequest(undefined);
        openOverlay();
        return;
      }
      const alias = aliases?.[next];
      const destination = alias ? alias.tab : next;
      setRevealRequest(destination === settingsTab && settingId ? { id: settingId } : undefined);
      setTab(destination, alias?.hash);
      focusPage(destination);
      if (alias) reveal(alias.revealId, { focus: false });
    },
    [openOverlay, setTab],
  );

  /** `navigate` for an untrusted id (a native event); unknown ids are ignored. */
  const navigateIfValid = useCallback(
    (tab: string | undefined) => {
      if (tab && ref.current.validTabs.has(tab as T)) navigate(tab as T);
    },
    [navigate],
  );

  /** Opens the overlay with a payload (a file path); an already open overlay keeps its own. */
  const openOverlayWith = useCallback(
    (payload?: string) => {
      if (!overlayOpen) setOverlayPayload(payload);
      openOverlay();
    },
    [openOverlay, overlayOpen],
  );
  const dismissOverlay = useCallback(() => {
    setOverlayPayload(undefined);
    closeOverlay();
  }, [closeOverlay]);

  return { navigate, navigateIfValid, revealRequest, overlayPayload, openOverlayWith, dismissOverlay };
}

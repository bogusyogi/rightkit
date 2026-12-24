// Navigation and settings state of a hub window: the settings read with retry and change events, and moving
// between pages, an overlay page and a settings row. Page ids, aliases and commands belong to the host.
import { useCallback, useEffect, useRef, useState } from "react";
import { useWindowCustomEvent } from "./hub-boot.js";
import { usePersistedState } from "./react/hooks.js";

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

export interface UseHubSectionOptions {
  /** Storage key of the page shown last. */
  storageKey: string;
  home: string;
  isSection: (id: string) => boolean;
  /** Ids that stand for another page when they come from storage or the native side. */
  aliases?: Readonly<Record<string, string>>;
  /** Ids that open something over the page instead of showing one. A stored one reads as `home`. */
  overlays?: Readonly<Record<string, () => void>>;
  /** Subscribes to the native side's requests for a page; resolves the unsubscribe. */
  onShow: (show: (id: string) => void) => Promise<() => void>;
  /** Tells the native side the page listens; resolves the page it wants first. */
  ready: () => Promise<string | null | undefined>;
}

/** The page a hub window shows: stored across reloads, and set by the native side. An unknown id from either is ignored. */
export function useHubSection(options: UseHubSectionOptions): [string, (id: string) => void] {
  const ref = useRef(options);
  ref.current = options;
  const resolve = (id: string | null | undefined): string | null => {
    const { aliases = {}, isSection } = ref.current;
    if (!id) return null;
    return Object.hasOwn(aliases, id) ? aliases[id] : isSection(id) ? id : null;
  };
  const overlay = (id: string) => {
    const { overlays = {} } = ref.current;
    return Object.hasOwn(overlays, id) ? overlays[id] : null;
  };
  const [active, setPage] = usePersistedState<string>(options.storageKey, options.home, {
    parse: (raw) => (overlay(raw) ? null : resolve(raw)) ?? ref.current.home,
    serialize: (id) => id,
  });
  const show = useCallback((id: string) => {
    const open = overlay(id);
    if (open) open();
    else setPage(id);
  }, [setPage]);
  useEffect(() => {
    const showNative = (id: string | null | undefined) => {
      const known = resolve(id);
      if (known) show(known);
    };
    const stop = ref.current.onShow(showNative);
    void stop.then(() => ref.current.ready()).then(showNative).catch(() => {});
    return () => void stop.then((off) => off());
  }, [show]);
  return [active, show];
}

export interface UseHubModeOptions {
  active: string;
  navigate: (id: string) => void;
  home: string;
  /** False until the host has said whether the mode is on. */
  known: boolean;
  on: boolean;
  /** The first page of the mode. */
  modeHome: string;
  /** The pages only the mode has. */
  inMode: (id: string) => boolean;
  /** A page that is switched off. */
  isOff: (id: string) => boolean;
  /** Pages shown in place of others. */
  redirects?: Readonly<Record<string, string>>;
}

/**
 * The page to draw in a hub with an optional mode that has its own pages. Turning the mode on, or starting with it on at
 * `home`, goes to `modeHome`; turning it off leaves its pages. A page that is off, or of a mode that is off, reads as `home`.
 */
export function useHubMode({ active, navigate, home, known, on, modeHome, inMode, isOff, redirects = {} }: UseHubModeOptions): string {
  const last = useRef<boolean | null>(null);
  const away = inMode(active);
  useEffect(() => {
    if (!known) return;
    const previous = last.current;
    last.current = on;
    if (on && (previous === false || (previous === null && active === home))) navigate(modeHome);
    else if (!on && previous === true && away) navigate(home);
  }, [active, away, home, known, modeHome, navigate, on]);
  if (Object.hasOwn(redirects, active)) return redirects[active];
  return isOff(active) || (!on && away) ? home : active;
}

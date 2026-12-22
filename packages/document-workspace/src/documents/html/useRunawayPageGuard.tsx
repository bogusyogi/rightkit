import { useEffect, useLayoutEffect, useState } from "react";

/** The page whose scripts are starting right now. Still set at the next launch only when that page
 *  never gave the window back. */
const STARTING_PAGE_KEY = "vr.html.starting";
/** How long a page has to run with the window responsive before it counts as started. */
const STARTED_AFTER_MS = 5000;

const clearStartingPage = () => localStorage.removeItem(STARTING_PAGE_KEY);

/**
 * A page shares the window's thread, so one that never stops looping freezes the app, and restoring
 * its tab would freeze every launch after that. The page is marked while it starts; a mark that
 * survived opens the page with scripts off.
 */
export function useRunawayPageGuard({
  entryPath,
  activePath,
  starting,
  scriptsOn,
  turnScriptsOff,
}: {
  entryPath: string;
  activePath: string;
  /** The page is in view and its content is ready to run. */
  starting: boolean;
  scriptsOn: boolean;
  turnScriptsOff: () => void;
}): { holdScripts: boolean; stoppedLastTime: boolean } {
  const [stoppedLastTime, setStoppedLastTime] = useState(
    () => localStorage.getItem(STARTING_PAGE_KEY) === entryPath,
  );
  const [holdScripts, setHoldScripts] = useState(stoppedLastTime);

  // The caller owns the scripts switch: ask it to turn off, and hold until it has.
  // biome-ignore lint/correctness/useExhaustiveDependencies: asked once, when the tab opens
  useEffect(() => {
    if (!holdScripts) return;
    clearStartingPage();
    turnScriptsOff();
  }, []);
  useEffect(() => {
    if (holdScripts && !scriptsOn) setHoldScripts(false);
    if (!holdScripts && scriptsOn) setStoppedLastTime(false);
  }, [holdScripts, scriptsOn]);

  const running = starting && scriptsOn && !holdScripts;
  useLayoutEffect(() => {
    if (!running) return;
    localStorage.setItem(STARTING_PAGE_KEY, activePath);
    const timer = window.setTimeout(clearStartingPage, STARTED_AFTER_MS);
    window.addEventListener("pagehide", clearStartingPage);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pagehide", clearStartingPage);
      clearStartingPage();
    };
  }, [running, activePath]);

  return { holdScripts, stoppedLastTime };
}

export function HtmlScriptsStoppedNotice({ onTurnOn }: { onTurnOn: () => void }) {
  return (
    <div
      data-vr-scripts-stopped-notice
      role="status"
      className="no-print absolute right-3 top-2 z-50 flex max-w-[80%] items-center gap-2 rounded border border-line bg-panel-2 px-2 py-1 text-[12px] text-muted shadow-lg"
    >
      <span>Scripts are off. The app stopped last time while this page was starting.</span>
      <button type="button" className="shrink-0 text-accent underline" onClick={onTurnOn}>
        Turn scripts on
      </button>
    </div>
  );
}

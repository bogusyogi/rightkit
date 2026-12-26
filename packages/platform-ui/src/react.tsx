import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactElement, type RefObject } from "react";
import { formatChord, getPlatform, loadPlatform, type Platform } from "./index.js";

export interface WordmarkProps {
  /** The name the outlines draw; it is the accessible label. */
  name: string;
  viewBox: string;
  /** Drawn size. `em` values follow the font size around the wordmark. */
  width: number | string;
  height: number | string;
  /** Path data filled with `currentColor`. */
  paths: readonly string[];
  /** Path data filled with `accent`. */
  accentPaths?: readonly string[];
  /** Colour of `accentPaths`; any CSS colour or `var()`. Default `currentColor`. */
  accent?: string;
  className?: string;
}

/** A wordmark drawn from the host's own outlines, so no font file ships. */
export function Wordmark({ name, viewBox, width, height, paths, accentPaths = [], accent = "currentColor", className }: WordmarkProps): ReactElement {
  return (
    <svg role="img" aria-label={name} focusable="false" viewBox={viewBox} className={className} style={{ display: "block", width, height }}>
      <g fill="currentColor">
        {paths.map((d) => <path key={d} d={d} />)}
      </g>
      <g style={{ fill: accent }}>
        {accentPaths.map((d) => <path key={d} d={d} />)}
      </g>
    </svg>
  );
}

export interface KbdProps {
  chord: string;
  platform?: Platform;
  gap?: number;
  className?: string;
  keyClassName?: string;
  ariaLabel?: string;
}

/**
 * The native OS is static for the lifetime of a mounted app. The first render uses the synchronous
 * platform; the native `plugin-os` value replaces it once it has loaded (a no-op when unavailable).
 */
export function usePlatform(): Platform {
  const [platform, setPlatform] = useState<Platform>(getPlatform);
  useEffect(() => {
    let live = true;
    void loadPlatform().then((next) => {
      if (live) setPlatform(next);
    });
    return () => {
      live = false;
    };
  }, []);
  return platform;
}

export function Kbd({
  chord,
  platform = getPlatform(),
  gap = 4,
  className = "rightkit-kbd-chord",
  keyClassName = "rightkit-kbd-key",
  ariaLabel,
}: KbdProps): ReactElement {
  const keys = formatChord(chord, platform);
  return (
    <span
      className={className}
      aria-label={ariaLabel ?? keys.join(" + ")}
      style={{ "--rightkit-kbd-gap": `${gap}px` } as CSSProperties}
    >
      {keys.map((key, index) => (
        <kbd key={`${key}-${index}`} className={keyClassName}>
          {key}
        </kbd>
      ))}
    </span>
  );
}

/** An element's rectangle in window logical pixels. */
export interface ElementRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** A box as window logical pixels, or null while it has no area to report. */
export function elementRect(box: { left: number; top: number; width: number; height: number }): ElementRect | null {
  const r = { x: Math.round(box.left), y: Math.round(box.top), width: Math.round(box.width), height: Math.round(box.height) };
  return r.width < 1 || r.height < 1 ? null : r;
}

/**
 * Reports an element's rectangle when it or the window is resized, and only when the rectangle changed. A native view placed over the
 * element follows these reports. `report` should be stable (`useCallback`); a change to it re-attaches the observers.
 */
export function useRectReporter(ref: RefObject<HTMLElement | null>, report: (r: ElementRect) => void, active = true): void {
  const last = useRef("");
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !active) return;
    const send = () => {
      const r = elementRect(el.getBoundingClientRect());
      if (!r) return;
      const key = `${r.x},${r.y},${r.width},${r.height}`;
      if (key === last.current) return;
      last.current = key;
      report(r);
    };
    send();
    const ro = new ResizeObserver(send);
    ro.observe(el);
    window.addEventListener("resize", send);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", send);
    };
  }, [ref, report, active]);
}

import { createContext, createElement, useContext, type ReactNode } from "react";

/**
 * The label shapes the package's own logic reads. The wording itself belongs to the app, which supplies
 * it through SystemLabelsProvider.
 */
export type SystemLabels = {
  api: {
    reclaimable: (size: string) => string;
    justNow: string;
    minutesAgo: (minutes: number) => string;
    hoursAgo: (hours: number) => string;
  };
  storage: {
    trash: string;
    recycleBin: string;
    upToLabel: string;
    kindLabels: Record<string, string>;
    sizeFilters: Record<string, string>;
    changedFilters: Record<string, string>;
    couldNotCopy: (error: string) => string;
    eligibleToMove: (size: string) => string;
    headlineLooking: string;
    homeFolder: string;
    nothingToClear: string;
    refreshWatchFailed: (error: string) => string;
    refreshing: string;
    savedCopy: (saved: string, output: string, outputBytes: string) => string;
    savedSuffix: string;
    scanning: string;
    skippedCount: (count: number) => string;
    movedToTrash: (trash: string, size: string, skipped: string) => string;
    trashFreesNothing: (trash: string) => string;
    updated: (when: string) => string;
    wholeDrive: string;
  };
};
export type SystemLabelOverrides = { [K in keyof SystemLabels]?: Partial<SystemLabels[K]> };
let locale: string | undefined;
/** The locale the views format dates and times in; undefined is the runtime default. */
/** A host's wording with another language's strings merged over each section of `base`. */
export const mergeSystemLabels = <T extends object>(base: T, overrides: { [K in keyof T]?: Partial<T[K]> }): T =>
  Object.fromEntries(
    Object.entries(base).map(([key, value]) => [key, { ...(value as object), ...(overrides[key as keyof T] as object | undefined) }]),
  ) as T;

export const dateLocale = (): string | undefined => locale;
const LabelsContext = createContext<SystemLabels | undefined>(undefined);
/** The full label set; the app merges its wording with the locale's strings before passing it in. */
export function SystemLabelsProvider({ labels, locale: next, children }: { labels: SystemLabels; locale?: string; children?: ReactNode }) {
  locale = next;
  return createElement(LabelsContext.Provider, { value: labels }, children);
}
export const useSystemLabels = (): SystemLabels => {
  const labels = useContext(LabelsContext);
  if (!labels) throw new Error("useSystemLabels: render inside SystemLabelsProvider");
  return labels;
};

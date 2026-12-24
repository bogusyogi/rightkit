// Settings values as a host publishes them, and the field drafts that are written back through `set`.
import { useDraftCommit } from "./draft-commit.js";

export type SettingValues = Record<string, unknown>;
export type SetSetting = (key: string, value: unknown) => void;

export const isFiniteNumber = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

/** A list the host publishes as an array, or as the JSON text of one. */
export const asSettingList = (v: unknown): string[] => {
  if (Array.isArray(v)) return v.map(String);
  if (typeof v === "string" && v.trim() !== "") {
    try {
      const parsed: unknown = JSON.parse(v);
      return Array.isArray(parsed) ? parsed.map(String) : [];
    } catch {
      return [];
    }
  }
  return [];
};

/** A list in the shape the host published it in: JSON text stays JSON text. */
export const listInShapeOf = (published: unknown, next: string[]): unknown => (typeof published === "string" ? JSON.stringify(next) : next);

/** A whole number held to `min`..`max`; an empty or unreadable draft writes nothing. */
export function useNumberDraft(s: SettingValues, set: SetSetting, k: string, min: number, max: number) {
  const published = s[k];
  return useDraftCommit(String(published), (draft) => {
    const n = Math.round(Number(draft));
    if (!isFiniteNumber(published) || draft.trim() === "" || !Number.isFinite(n)) return;
    const next = Math.min(max, Math.max(min, n));
    if (next !== published) set(k, next);
  });
}

export function useTextDraft(s: SettingValues, set: SetSetting, k: string) {
  const published = s[k];
  return useDraftCommit(typeof published === "string" ? published : "", (draft) => {
    const next = draft.trim();
    if (next !== published) set(k, next);
  });
}

/** One entry per line, written in the shape it was published in. */
export function useListDraft(s: SettingValues, set: SetSetting, k: string) {
  const published = s[k];
  const list = k in s ? asSettingList(published) : [];
  const field = useDraftCommit(list.join("\n"), (draft) => {
    const next = draft.split("\n").map((l) => l.trim()).filter((l) => l !== "");
    if (next.join("\n") === list.join("\n")) return;
    set(k, listInShapeOf(published, next));
  });
  return { ...field, list };
}

/** A list setting published as an array, else `fallback`. */
export const listSettingOr = (v: unknown, fallback: string[]): string[] => (Array.isArray(v) ? (v as string[]) : fallback);

/** The items the host offers; all of them when it does not say. */
export const offeredItems = <T extends { id: string }>(items: readonly T[], offered: unknown): T[] =>
  items.filter((item) => !Array.isArray(offered) || offered.includes(item.id));

/** An item named in `needs` is offered only once the host publishes the setting it names; the others always are. */
export const offeredWhenPublished = <T extends { id: string }>(items: readonly T[], values: object, needs: Readonly<Record<string, string>>): T[] =>
  items.filter((item) => {
    const key = needs[item.id];
    return key === undefined || key in values;
  });

/** The settings under a parent setting show while it is on, and a search finds them while it is off. */
export const subSettingsShown = (parent: unknown, searching: boolean): boolean => Boolean(parent) || searching;

/** True where the page or the host says it runs on Windows. */
export const onWindowsHost = (page: boolean, reported: unknown): boolean => page || reported === "windows";

/** A number row's limits: the row's own, then the setting's declared ones, else the safe integers. */
export const numberBounds = (own: { min?: number; max?: number }, spec: { min?: number; max?: number } | undefined): { min: number; max: number } => ({
  min: own.min ?? spec?.min ?? Number.MIN_SAFE_INTEGER,
  max: own.max ?? spec?.max ?? Number.MAX_SAFE_INTEGER,
});

/** Whether the host on `platform` is expected to publish a setting. */
export const publishedOn = (spec: { publishedBy: string } | undefined, platform: string): boolean =>
  spec !== undefined && (spec.publishedBy === "both" || spec.publishedBy === platform);

/** A setting's row: shown once published, "unpublished" where this platform's host should publish it and has not, else hidden. */
export const rowPresence = (values: object, key: string, spec: { publishedBy: string } | undefined, platform: string): "shown" | "unpublished" | "hidden" =>
  key in values ? "shown" : publishedOn(spec, platform) ? "unpublished" : "hidden";

/** A switch that reads its declared default until the host publishes a value: anything but `false` is on. */
export const switchOn = (published: unknown, declared: unknown): boolean => (published ?? declared) !== false;

/** A choice that depends on a switch: it reads its declared default while the host publishes none or an empty one, and cannot be changed while the switch is off. */
export const dependentChoice = (published: unknown, declared: unknown, on: boolean): { value: string; disabled: boolean } => ({
  value: String(published || declared || ""),
  disabled: !on,
});

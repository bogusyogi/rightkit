// Settings rows bound to a published record of values: a row shows what the host publishes and writes back through `set`.
// The host owns the keys, the words, the class names and which keys each platform publishes.
import { Input, SegmentedControl, Select, Slider, Textarea, Toggle } from "@rightkit/react-shell/react";
import { useDraftCommit } from "./draft-commit.js";
import { SettingRow } from "./primitives.js";

export type SettingValues = Record<string, unknown>;
export type SetSetting = (key: string, value: unknown) => void;

export interface ValueRowClassNames {
  row?: string;
  input?: string;
}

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

export interface ValueRowProps {
  s: SettingValues;
  set: SetSetting;
  k: string;
  label: string;
  note?: string;
  classNames?: ValueRowClassNames;
}

export function SwitchRow({ s, set, k, label, note, disabled, classNames: c = {} }: ValueRowProps & { disabled?: boolean }) {
  if (!(k in s)) return null;
  return (
    <SettingRow className={c.row} label={label} description={note}>
      <Toggle checked={Boolean(s[k])} disabled={disabled} onChange={(v) => set(k, v)} label={label} />
    </SettingRow>
  );
}

export function NumberRow({ s, set, k, label, note, min, max, classNames: c = {} }: ValueRowProps & { min: number; max: number }) {
  const published = s[k];
  const { value, setDraft, commit } = useDraftCommit(String(published), (draft) => {
    const n = Math.round(Number(draft));
    if (!isFiniteNumber(published) || draft.trim() === "" || !Number.isFinite(n)) return;
    const next = Math.min(max, Math.max(min, n));
    if (next !== published) set(k, next);
  });
  if (!isFiniteNumber(published)) return null;
  return (
    <SettingRow className={c.row} label={label} description={note}>
      <Input type="number" className={c.input} aria-label={label} min={min} max={max} step={1}
        value={value}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} />
    </SettingRow>
  );
}

export function TextRow({ s, set, k, label, note, classNames: c = {} }: ValueRowProps) {
  const published = s[k];
  const { value, setDraft, commit } = useDraftCommit(typeof published === "string" ? published : "", (draft) => {
    const next = draft.trim();
    if (next !== published) set(k, next);
  });
  if (typeof published !== "string") return null;
  return (
    <SettingRow className={c.row} label={label} description={note}>
      <Input type="text" className={c.input} aria-label={label} spellCheck={false}
        value={value}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} />
    </SettingRow>
  );
}

/** One entry per line. */
export function ListRow({ s, set, k, label, note, classNames: c = {} }: ValueRowProps) {
  const published = s[k];
  const list = k in s ? asSettingList(published) : [];
  const { value, setDraft, commit } = useDraftCommit(list.join("\n"), (draft) => {
    const next = draft.split("\n").map((l) => l.trim()).filter((l) => l !== "");
    if (next.join("\n") === list.join("\n")) return;
    set(k, listInShapeOf(published, next));
  });
  if (!(k in s)) return null;
  return (
    <SettingRow className={c.row} label={label} description={note}>
      <Textarea unstyled className={c.input} aria-label={label} rows={Math.min(8, Math.max(3, list.length + 1))} spellCheck={false}
        value={value}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit} />
    </SettingRow>
  );
}

export interface SettingRowsContext {
  s: SettingValues;
  set: SetSetting;
  /** Whether this platform publishes `key`; a published key that is missing is shown as needing a newer service. */
  publishedHere: (key: string) => boolean;
  /** The choices the host offers per key. */
  options: Record<string, string[]>;
  optionName: (key: string, option: string) => string;
  labels: { unpublishedNote: string; unpublishedStatus: string };
  classNames?: ValueRowClassNames & { sub?: string; slider?: string; sliderValue?: string };
}

/** The switch, pick, choice and slider rows of one settings page. */
export function createSettingRows({ s, set, publishedHere, options: offered, optionName, labels, classNames: c = {} }: SettingRowsContext) {
  const has = (key: string) => key in s;
  const unpublished = (text: string, note?: string) => (
    <SettingRow className={c.row} label={text} description={note ?? labels.unpublishedNote}>
      <span className={c.sub}>{labels.unpublishedStatus}</span>
    </SettingRow>
  );
  const bool = (key: string, text: string, note?: string) => !has(key) ? (publishedHere(key) ? unpublished(text, note) : null) : (
    <SettingRow className={c.row} label={text} description={note}>
      <Toggle checked={Boolean(s[key])} onChange={(v) => set(key, v)} label={text} />
    </SettingRow>
  );
  const pick = (key: string, text: string, options: Array<[string, string]>, note?: string) => !has(key) ? (publishedHere(key) ? unpublished(text, note) : null) : (
    <SettingRow className={c.row} label={text} description={note}>
      <Select label={text} value={String(s[key])} onChange={(v) => set(key, v)}
        options={options.map(([value, name]) => ({ value, label: name }))} />
    </SettingRow>
  );
  const choice = (key: string, text: string, segmented = true, note?: string) => {
    const options = offered[key] ?? [];
    if (options.length === 0) return null;
    const named = options.map((o) => ({ value: o, label: optionName(key, o) }));
    return (
      <SettingRow className={c.row} label={text} description={note}>
        {segmented && options.length <= 4 ? (
          <SegmentedControl label={text} value={String(s[key])} options={named} onChange={(v) => set(key, v)} />
        ) : (
          <Select label={text} value={String(s[key])} onChange={(v) => set(key, v)} options={named} />
        )}
      </SettingRow>
    );
  };
  const slider = (key: string, text: string, min: number, max: number, step: number, percent = false) => !isFiniteNumber(s[key]) ? null : (
    <SettingRow className={c.row} label={text}>
      <span className={c.slider}>
        <Slider min={min} max={max} step={step} value={Number(s[key])} label={text} onChange={(v) => set(key, v)} />
        <span className={c.sliderValue}>
          {percent ? `${Math.round(Number(s[key]) * 100)}%` : `${Number(s[key]).toFixed(2)}×`}
        </span>
      </span>
    </SettingRow>
  );
  return { has, unpublished, bool, pick, choice, slider };
}

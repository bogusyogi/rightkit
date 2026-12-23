// Rows for global shortcuts and window habits of a desktop host: record a key combination, the window-move shortcuts by
// group, and the list of apps that quit when their last window closes. The host owns the keys, how a chord is written,
// which modifiers its platform records, and every word.
import { useState, type ReactNode } from "react";
import { Button, Select, Toggle, useNativeShortcutCapture, type NativeShortcutCaptureOptions } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";
import { useSettingsSearch } from "./search.js";
import type { SetSetting, SettingValues } from "./rows.js";

/** How the platform's modifiers and Backspace are recorded. */
export type ShortcutModifiers = Pick<NativeShortcutCaptureOptions, "alt" | "meta" | "backspace">;

export interface ShortcutClassNames {
  group?: string;
  rows?: string;
  row?: string;
  sub?: string;
  keys?: string;
  line?: string;
  foot?: string;
  warn?: string;
  subgroup?: string;
  subhead?: string;
  error?: string;
}

const join = (...parts: Array<string | undefined>) => parts.filter(Boolean).join(" ");

export interface RecordedShortcutLabels {
  pressShortcut: string;
  buttonCancel: string;
  buttonSet: string;
}

/** One stored chord with a button that records a new one; a problem is shown under the row. */
export function RecordedShortcutRow({ label, description, shown, modifiers, onRecord, problem, labels, classNames: c = {} }: {
  label: string;
  description: string;
  /** The chord as the host writes it. */
  shown: string;
  modifiers: ShortcutModifiers;
  onRecord: (shortcut: string) => void;
  problem?: string | null;
  labels: RecordedShortcutLabels;
  classNames?: ShortcutClassNames;
}) {
  const [recording, setRecording] = useState(false);
  useNativeShortcutCapture({
    ...modifiers,
    active: recording,
    onRecord: (shortcut) => {
      onRecord(shortcut);
      setRecording(false);
    },
    onCancel: () => setRecording(false),
  });
  return (
    <>
      <SettingRow className={c.row} label={label} description={description}>
        <span className={c.line}>
          <span className={c.keys}>{recording ? labels.pressShortcut : shown}</span>
          <Button size="sm" variant="ghost" onClick={() => setRecording(!recording)}>{recording ? labels.buttonCancel : labels.buttonSet}</Button>
        </span>
      </SettingRow>
      {problem ? <div className={join(c.error, c.foot)} role="alert">{problem}</div> : null}
    </>
  );
}

/** A chord with a clear button; the error is part of the row. */
export function ClearableShortcutRow({ label, description, value, modifiers, onRecord, labels, classNames: c = {} }: {
  label: string;
  description: string;
  value: { shortcut: string; display: string; error: string };
  modifiers: ShortcutModifiers;
  onRecord: (shortcut: string) => void;
  labels: RecordedShortcutLabels & { none: string; buttonClear: string };
  classNames?: ShortcutClassNames;
}) {
  const [recording, setRecording] = useState(false);
  useNativeShortcutCapture({
    ...modifiers,
    active: recording,
    onRecord: (shortcut) => {
      onRecord(shortcut);
      setRecording(false);
    },
    onCancel: () => setRecording(false),
  });
  return (
    <SettingRow className={c.row} label={label} description={description}>
      <span className={c.line}>
        <span className={c.keys}>{recording ? labels.pressShortcut : value.display || labels.none}</span>
        <Button size="sm" variant="ghost" onClick={() => setRecording(!recording)}>
          {recording ? labels.buttonCancel : labels.buttonSet}
        </Button>
        {value.shortcut !== "" && !recording && (
          <Button size="sm" variant="ghost" onClick={() => onRecord("")}>{labels.buttonClear}</Button>
        )}
      </span>
      {value.error && <div className={c.error} role="alert">{value.error}</div>}
    </SettingRow>
  );
}

export interface WindowShortcutState {
  id: string;
  title: string;
  group: string;
  groupTitle: string;
  shortcut: string;
  display: string;
  default: string;
  error: string;
}

export interface WindowManagementState {
  enabled: boolean;
  actions: WindowShortcutState[];
}

export interface WindowManagementLabels {
  groupWindowManagement: string;
  noteWindowParentOff: string;
  labelMoveWindows: string;
  noteShortcutsNeedAccessibility: string;
  pressShortcut: string;
  none: string;
  shortcutToggleLabel: (title: string) => string;
  buttonCancel: string;
  buttonChange: string;
  labelShortcuts: string;
  buttonResetDefaults: string;
}

export function WindowManagementGroup({ w, accessibility, s, set, modifiers, moveNote, shortcutsNote, defaults, labels: t, classNames: c = {} }: {
  w: WindowManagementState;
  accessibility: boolean;
  s: SettingValues;
  set: SetSetting;
  modifiers: ShortcutModifiers;
  moveNote: string;
  shortcutsNote: string;
  /** What `windowHotkeys` is set to so the host restores its defaults. */
  defaults: unknown;
  labels: WindowManagementLabels;
  classNames?: ShortcutClassNames;
}) {
  const [recording, setRecording] = useState<string | null>(null);
  useNativeShortcutCapture({
    ...modifiers,
    active: Boolean(recording),
    onRecord: (shortcut) => {
      set(`windowHotkey.${recording}`, shortcut);
      setRecording(null);
    },
    onCancel: () => setRecording(null),
  });

  const searching = useSettingsSearch().active;
  const wmOn = Boolean(s.windowManagementEnabled);
  const wmShown = wmOn || searching;
  const parentNote = wmOn ? undefined : t.noteWindowParentOff;
  const groups = new Map<string, { title: string; items: WindowShortcutState[] }>();
  for (const action of w.actions) {
    const group = groups.get(action.group) ?? { title: action.groupTitle, items: [] };
    group.items.push(action);
    groups.set(action.group, group);
  }

  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.groupWindowManagement}>
      <SettingRow className={c.row} label={t.labelMoveWindows} description={moveNote}>
        <Toggle checked={wmOn} onChange={(v) => set("windowManagementEnabled", v)} label={t.labelMoveWindows} />
      </SettingRow>
      {wmOn && !accessibility && (
        <div className={join(c.sub, c.foot, c.warn)} role="status">{t.noteShortcutsNeedAccessibility}</div>
      )}
      {wmShown && [...groups.entries()].map(([id, group]) => (
        <div key={id} className={c.subgroup}>
          <div className={c.subhead}>{group.title}</div>
          {group.items.map((action) => (
            <SettingRow className={c.row} key={action.id} label={action.title} description={parentNote}>
              <span className={c.line}>
                <span className={c.keys}>
                  {recording === action.id ? t.pressShortcut : action.display || t.none}
                </span>
                <Toggle checked={action.shortcut !== ""} label={t.shortcutToggleLabel(action.title)}
                  onChange={(on) => {
                    if (!on) set(`windowHotkey.${action.id}`, "");
                    else if (action.default) set(`windowHotkey.${action.id}`, action.default);
                    else setRecording(action.id);
                  }} />
                <Button size="sm" variant="ghost"
                  onClick={() => setRecording(recording === action.id ? null : action.id)}>
                  {recording === action.id ? t.buttonCancel : t.buttonChange}
                </Button>
              </span>
              {action.error && <div className={c.error} role="alert">{action.error}</div>}
            </SettingRow>
          ))}
        </div>
      ))}
      {wmShown && (
        <SettingRow className={c.row} label={t.labelShortcuts} description={shortcutsNote}>
          <Button size="sm" variant="secondary" onClick={() => set("windowHotkeys", defaults)}>{t.buttonResetDefaults}</Button>
        </SettingRow>
      )}
    </SettingsGroup>
  );
}

export interface AppReference {
  id: string;
  name: string;
}

export function AutoQuitRows({ enabled, searching, apps, running, onChange, labels: t, classNames: c = {} }: {
  enabled: boolean;
  searching: boolean;
  apps: AppReference[];
  running: AppReference[];
  onChange: (ids: string[]) => void;
  labels: {
    noteAutoQuitInactive: (id: string) => string;
    buttonRemove: string;
    labelAddRunningApp: string;
    labelRunningAppToAdd: string;
    optionChoose: string;
    buttonAdd: string;
  };
  classNames?: { row?: string; line?: string };
}): ReactNode {
  const [pick, setPick] = useState("");
  const listed = apps.map((a) => a.id);
  const addable = running.filter((a) => !listed.includes(a.id));
  if (!enabled && !searching) return null;
  return (
    <>
      {apps.map((a) => (
        <SettingRow className={c.row} key={a.id} label={a.name} description={enabled ? a.id : t.noteAutoQuitInactive(a.id)}>
          <Button size="sm" variant="ghost" onClick={() => onChange(listed.filter((id) => id !== a.id))}>{t.buttonRemove}</Button>
        </SettingRow>
      ))}
      <SettingRow className={c.row} label={t.labelAddRunningApp}>
        <span className={c.line}>
          <Select label={t.labelRunningAppToAdd} value={pick} onChange={setPick}
            options={[{ value: "", label: t.optionChoose }, ...addable.map((a) => ({ value: a.id, label: a.name }))]} />
          <Button size="sm" variant="secondary" disabled={!pick}
            onClick={() => { onChange([...listed, pick]); setPick(""); }}>{t.buttonAdd}</Button>
        </span>
      </SettingRow>
    </>
  );
}

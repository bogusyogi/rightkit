// The editable lists of a keyboard launcher: folders, pinned apps, app and shortcut hotkeys, quicklinks, snippets,
// aliases, notes and commands, saved together. The host owns where the lists are stored, the platform, the example
// values and every word.
import { useEffect, useState, type ReactNode } from "react";
import { Button, Checkbox, Input, Textarea, useNativeShortcutCapture } from "@rightkit/react-shell/react";
import { SettingsItem, useSettingsSearch } from "./search.js";

export interface LauncherAliasLabels {
  aliasNeedsNameAndAlias: string;
  aliasFormat: string;
  aliasTaken: string;
}

export interface LauncherListsLabels extends LauncherAliasLabels {
  add: string;
  addAppHotkey: string;
  addCommand: string;
  addQuicklink: string;
  addSnippet: string;
  alias: string;
  aliasesNote: string;
  aliasesTitle: string;
  alreadyUsesHotkey: (shortcut: string) => string;
  appHotkeysNote: (note: string) => string;
  appHotkeysTitle: string;
  cancel: string;
  clear: string;
  commandsMacNote: string;
  commandsTitle: string;
  commandsWinNote: string;
  foldersMacNote: string;
  foldersTitle: string;
  foldersWinNote: string;
  hotkey: string;
  hotkeyNote: string;
  keyCommand: string;
  keyControl: string;
  keyOption: string;
  keyShift: string;
  keyword: string;
  listsSaved: string;
  name: string;
  noShortcuts: string;
  none: string;
  notSaved: string;
  notesInLauncher: string;
  notesMacNote: string;
  notesTitle: string;
  notesWinNote: string;
  pinnedMacNote: string;
  pinnedTitle: string;
  pinnedWinNote: string;
  pressShortcut: string;
  quicklinksNote: string;
  quicklinksTitle: string;
  remove: string;
  saveLists: string;
  set: string;
  shortcutHotkeysNote: string;
  shortcutHotkeysTitle: string;
  shortcutName: string;
  shortcutNameExample: string;
  snippetPlaceholder: string;
  snippetText: string;
  snippetsNote: string;
  snippetsTitle: string;
}

export interface LauncherListsClassNames {
  line?: string;
  input?: string;
  sub?: string;
  keys?: string;
  path?: string;
  list?: string;
  section?: string;
  text?: string;
  savebar?: string;
}

export interface LauncherConfig {
  pinnedApps: string[];
  fileFolders: string[];
  appHotkeys: { path: string; hotkey: string }[];
  quicklinks: { name: string; keyword: string; template: string }[];
  snippets: { name: string; keyword: string; body: string }[];
  commands: { name: string; keyword: string; command: string; hotkey: string }[];
  notesEnabled: boolean;
  shortcutAliases: ShortcutAlias[];
  shortcutHotkeys: ShortcutHotkey[];
}

export interface ShortcutHotkey {
  shortcut: string;
  hotkey: string;
}

export function hotkeyTakenBy(list: ShortcutHotkey[], shortcut: string, hotkey: string): string | null {
  if (!hotkey) return null;
  return list.find((h) => h.shortcut !== shortcut && h.hotkey === hotkey)?.shortcut ?? null;
}

export interface ShortcutAlias {
  shortcut: string;
  alias: string;
}

export function aliasProblem(t: LauncherAliasLabels, list: ShortcutAlias[], index: number): string | null {
  const shortcut = list[index].shortcut.trim();
  const alias = list[index].alias.trim();
  if (!shortcut || !alias) return t.aliasNeedsNameAndAlias;
  if (!/^[A-Za-z0-9]{1,16}$/.test(alias)) return t.aliasFormat;
  const taken = list.some((other, j) => j !== index && other.alias.trim().toLowerCase() === alias.toLowerCase());
  return taken ? t.aliasTaken : null;
}

const blank = (): LauncherConfig => ({
  pinnedApps: [],
  fileFolders: [],
  appHotkeys: [],
  quicklinks: [],
  snippets: [],
  commands: [],
  notesEnabled: true,
  shortcutAliases: [],
  shortcutHotkeys: [],
});

export function parseLauncherConfig(raw: unknown): LauncherConfig {
  if (typeof raw !== "string" || raw === "") return blank();
  try {
    const parsed = JSON.parse(raw) as Partial<LauncherConfig>;
    return {
      pinnedApps: parsed.pinnedApps ?? [],
      fileFolders: parsed.fileFolders ?? [],
      appHotkeys: parsed.appHotkeys ?? [],
      quicklinks: parsed.quicklinks ?? [],
      snippets: parsed.snippets ?? [],
      commands: parsed.commands ?? [],
      notesEnabled: parsed.notesEnabled ?? true,
      shortcutAliases: parsed.shortcutAliases ?? [],
      shortcutHotkeys: parsed.shortcutHotkeys ?? [],
    };
  } catch {
    return blank();
  }
}

function AddLine({ placeholder, onAdd, labels: t, c }: { placeholder: string; onAdd: (value: string) => void; labels: LauncherListsLabels; c: LauncherListsClassNames }) {
  const [text, setText] = useState("");
  const add = () => {
    const value = text.trim();
    if (!value) return;
    onAdd(value);
    setText("");
  };
  return (
    <div className={c.line}>
      <Input
        className={c.input}
        aria-label={placeholder}
        value={text}
        placeholder={placeholder}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Enter") add(); }}
      />
      <Button size="sm" variant="secondary" disabled={!text.trim()} onClick={add}>{t.add}</Button>
    </div>
  );
}

function AliasAdd({ existing, onAdd, labels: t, c }: { existing: ShortcutAlias[]; onAdd: (value: ShortcutAlias) => void; labels: LauncherListsLabels; c: LauncherListsClassNames }) {
  const [shortcut, setShortcut] = useState("");
  const [alias, setAlias] = useState("");
  const candidate = [...existing, { shortcut, alias }];
  const typed = shortcut.trim() !== "" || alias.trim() !== "";
  const problem = typed ? aliasProblem(t, candidate, candidate.length - 1) : null;
  const add = () => {
    if (problem !== null || !typed) return;
    onAdd({ shortcut: shortcut.trim(), alias: alias.trim() });
    setShortcut("");
    setAlias("");
  };
  return (
    <>
      <div className={c.line}>
        <Input className={c.input} aria-label={t.shortcutName} placeholder={t.shortcutNameExample}
          value={shortcut} style={{ flex: "2 1 220px" }} onChange={(e) => setShortcut(e.target.value)} />
        <Input className={c.input} aria-label={t.alias} placeholder="ts"
          value={alias} style={{ flex: "1 1 110px" }} onChange={(e) => setAlias(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") add(); }} />
        <Button size="sm" variant="secondary" disabled={problem !== null || !typed} onClick={add}>{t.add}</Button>
      </div>
      {problem ? <div className={c.sub} role="status">{problem}</div> : null}
    </>
  );
}

function hotkeyText(t: LauncherListsLabels, raw: string): string {
  const names: Record<string, string> = {
    ctrl: t.keyControl,
    opt: t.keyOption,
    shift: t.keyShift,
    cmd: t.keyCommand,
  };
  return raw.split("+").map((p) => names[p] ?? (p.length === 1 ? p.toUpperCase() : p[0].toUpperCase() + p.slice(1))).join(" ");
}

function ShortcutHotkeyLine({ name, hotkey, takenBy, onChange, labels: t, c }: {
  name: string;
  hotkey: string;
  takenBy: string | null;
  onChange: (hotkey: string) => void;
  labels: LauncherListsLabels;
  c: LauncherListsClassNames;
}) {
  const [recording, setRecording] = useState(false);
  useNativeShortcutCapture({
    active: recording,
    alt: "opt",
    meta: "cmd",
    backspace: "delete",
    onRecord: (shortcut) => {
      onChange(shortcut);
      setRecording(false);
    },
    onCancel: () => setRecording(false),
  });
  return (
    <div className={c.list}>
      <div className={c.line}>
        <span className={c.sub} style={{ flex: "2 1 220px" }}>{name}</span>
        <span className={c.keys} style={{ flex: "1 1 110px" }}>
          {recording ? t.pressShortcut : hotkey ? hotkeyText(t, hotkey) : t.none}
        </span>
        <Button size="sm" variant="secondary" onClick={() => setRecording(!recording)}>{recording ? t.cancel : t.set}</Button>
        <Button size="sm" variant="ghost" disabled={!hotkey} onClick={() => onChange("")}>{t.clear}</Button>
      </div>
      {takenBy ? <div className={c.sub} role="status">{t.alreadyUsesHotkey(takenBy)}</div> : null}
    </div>
  );
}

function Section({ title, note, children, c }: { title: string; note?: string; children: ReactNode; c: LauncherListsClassNames }) {
  const { highlight } = useSettingsSearch();
  return (
    <SettingsItem className={c.section} text={`${title} ${note ?? ""}`}>
      <div className={c.text}>
        <strong>{highlight(title)}</strong>
        {note && <div className={c.sub}>{highlight(note)}</div>}
      </div>
      <div className={c.list}>{children}</div>
    </SettingsItem>
  );
}

export function LauncherLists({ raw, shortcutNames = [], onSave, windows, placeholders, labels: t, classNames: c = {} }: {
  raw: unknown;
  shortcutNames?: string[];
  onSave: (next: LauncherConfig) => void;
  /** Windows has no app hotkeys, aliases or shortcut hotkeys. */
  windows: boolean;
  placeholders: { folder: string; pinned: string; command: string; appPath: string; appHotkey: string; link: string };
  labels: LauncherListsLabels;
  classNames?: LauncherListsClassNames;
}) {
  const key = typeof raw === "string" ? raw : "";
  const [draft, setDraft] = useState<LauncherConfig>(() => parseLauncherConfig(key));
  const [dirty, setDirty] = useState(false);

  useEffect(() => {
    setDraft(parseLauncherConfig(key));
    setDirty(false);
  }, [key]);

  const edit = (next: LauncherConfig) => {
    setDraft(next);
    setDirty(true);
  };
  const input = (value: string, placeholder: string, onChange: (value: string) => void, flex = 1) => (
    <Input
      className={c.input}
      aria-label={placeholder}
      value={value}
      placeholder={placeholder}
      style={{ flex: `${flex} 1 ${flex * 110}px` }}
      onChange={(e) => onChange(e.target.value)}
    />
  );
  const removeAt = <T,>(list: T[], index: number) => list.filter((_, i) => i !== index);
  const hotkeyNote = t.hotkeyNote;

  return (
    <>
      {(
      <Section c={c} title={t.foldersTitle} note={windows ? t.foldersWinNote : t.foldersMacNote}>
        {draft.fileFolders.map((path, i) => (
          <div key={`folder-${i}`} className={c.line}>
            <span className={c.path}>{path}</span>
            <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, fileFolders: removeAt(draft.fileFolders, i) })}>{t.remove}</Button>
          </div>
        ))}
        <AddLine labels={t} c={c} placeholder={placeholders.folder} onAdd={(v) => edit({ ...draft, fileFolders: [...draft.fileFolders, v] })} />
      </Section>
      )}

      <Section c={c} title={t.pinnedTitle} note={windows ? t.pinnedWinNote : t.pinnedMacNote}>
        {draft.pinnedApps.map((path, i) => (
          <div key={`pin-${i}`} className={c.line}>
            <span className={c.path}>{path}</span>
            <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, pinnedApps: removeAt(draft.pinnedApps, i) })}>{t.remove}</Button>
          </div>
        ))}
        <AddLine labels={t} c={c} placeholder={placeholders.pinned} onAdd={(v) => edit({ ...draft, pinnedApps: [...draft.pinnedApps, v] })} />
      </Section>

      {!windows ? (
      <Section c={c} title={t.appHotkeysTitle} note={t.appHotkeysNote(hotkeyNote)}>
        {draft.appHotkeys.map((item, i) => (
          <div key={`app-hotkey-${i}`} className={c.line}>
            {input(item.path, placeholders.appPath, (v) => {
              const next = [...draft.appHotkeys];
              next[i] = { ...item, path: v };
              edit({ ...draft, appHotkeys: next });
            }, 2)}
            {input(item.hotkey, placeholders.appHotkey, (v) => {
              const next = [...draft.appHotkeys];
              next[i] = { ...item, hotkey: v };
              edit({ ...draft, appHotkeys: next });
            })}
            <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, appHotkeys: removeAt(draft.appHotkeys, i) })}>{t.remove}</Button>
          </div>
        ))}
        <Button size="sm" variant="secondary"
          onClick={() => edit({ ...draft, appHotkeys: [...draft.appHotkeys, { path: "", hotkey: "" }] })}>{t.addAppHotkey}</Button>
      </Section>
      ) : null}

      <Section c={c} title={t.quicklinksTitle} note={t.quicklinksNote}>
        {draft.quicklinks.map((item, i) => (
          <div key={`quicklink-${i}`} className={c.line}>
            {input(item.name, t.name, (v) => {
              const next = [...draft.quicklinks];
              next[i] = { ...item, name: v };
              edit({ ...draft, quicklinks: next });
            }, 1)}
            {input(item.keyword, t.keyword, (v) => {
              const next = [...draft.quicklinks];
              next[i] = { ...item, keyword: v };
              edit({ ...draft, quicklinks: next });
            }, 1)}
            {input(item.template, placeholders.link, (v) => {
              const next = [...draft.quicklinks];
              next[i] = { ...item, template: v };
              edit({ ...draft, quicklinks: next });
            }, 3)}
            <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, quicklinks: removeAt(draft.quicklinks, i) })}>{t.remove}</Button>
          </div>
        ))}
        <Button size="sm" variant="secondary"
          onClick={() => edit({ ...draft, quicklinks: [...draft.quicklinks, { name: "", keyword: "", template: "" }] })}>{t.addQuicklink}</Button>
      </Section>

      <Section c={c} title={t.snippetsTitle} note={t.snippetsNote}>
        {draft.snippets.map((item, i) => (
          <div key={`snippet-${i}`} className={c.list}>
            <div className={c.line}>
              {input(item.name, t.name, (v) => {
                const next = [...draft.snippets];
                next[i] = { ...item, name: v };
                edit({ ...draft, snippets: next });
              })}
              {input(item.keyword, t.keyword, (v) => {
                const next = [...draft.snippets];
                next[i] = { ...item, keyword: v };
                edit({ ...draft, snippets: next });
              })}
              <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, snippets: removeAt(draft.snippets, i) })}>{t.remove}</Button>
            </div>
            <Textarea
              unstyled
              className={c.input}
              aria-label={t.snippetText}
              rows={4}
              value={item.body}
              placeholder={t.snippetPlaceholder}
              onChange={(e) => {
                const next = [...draft.snippets];
                next[i] = { ...item, body: e.target.value };
                edit({ ...draft, snippets: next });
              }}
            />
          </div>
        ))}
        <Button size="sm" variant="secondary"
          onClick={() => edit({ ...draft, snippets: [...draft.snippets, { name: "", keyword: "", body: "" }] })}>{t.addSnippet}</Button>
      </Section>

      {!windows ? (
      <Section c={c} title={t.aliasesTitle} note={t.aliasesNote}>
        {draft.shortcutAliases.map((item, i) => {
          const problem = aliasProblem(t, draft.shortcutAliases, i);
          return (
            <div key={`alias-${i}`} className={c.list}>
              <div className={c.line}>
                {input(item.shortcut, t.shortcutName, (v) => {
                  const next = [...draft.shortcutAliases];
                  next[i] = { ...item, shortcut: v };
                  edit({ ...draft, shortcutAliases: next });
                }, 2)}
                {input(item.alias, t.alias, (v) => {
                  const next = [...draft.shortcutAliases];
                  next[i] = { ...item, alias: v };
                  edit({ ...draft, shortcutAliases: next });
                }, 1)}
                <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, shortcutAliases: removeAt(draft.shortcutAliases, i) })}>{t.remove}</Button>
              </div>
              {problem ? <div className={c.sub} role="status">{problem}</div> : null}
            </div>
          );
        })}
        <AliasAdd labels={t} c={c} existing={draft.shortcutAliases}
          onAdd={(value) => edit({ ...draft, shortcutAliases: [...draft.shortcutAliases, value] })} />
      </Section>
      ) : null}

      {!windows ? (
      <Section c={c} title={t.shortcutHotkeysTitle} note={t.shortcutHotkeysNote}>
        {(() => {
          const names = [...shortcutNames];
          draft.shortcutHotkeys.forEach((h) => { if (!names.includes(h.shortcut)) names.push(h.shortcut); });
          if (names.length === 0) {
            return <div className={c.sub} role="status">{t.noShortcuts}</div>;
          }
          return names.map((name) => {
            const hotkey = draft.shortcutHotkeys.find((h) => h.shortcut === name)?.hotkey ?? "";
            return (
              <ShortcutHotkeyLine labels={t} c={c} key={`shortcut-hotkey-${name}`} name={name} hotkey={hotkey}
                takenBy={hotkeyTakenBy(draft.shortcutHotkeys, name, hotkey)}
                onChange={(next) => edit({
                  ...draft,
                  shortcutHotkeys: [
                    ...draft.shortcutHotkeys.filter((h) => h.shortcut !== name),
                    ...(next ? [{ shortcut: name, hotkey: next }] : []),
                  ],
                })} />
            );
          });
        })()}
      </Section>
      ) : null}

      {windows ? (
      <Section c={c} title={t.notesTitle} note={t.notesWinNote}>
        <Checkbox className={c.line} checked={draft.notesEnabled}
          onChange={(on) => edit({ ...draft, notesEnabled: on })} label={t.notesInLauncher} />
      </Section>
      ) : (
      <Section c={c} title={t.notesTitle} note={t.notesMacNote}>
        <Checkbox className={c.line} checked={draft.notesEnabled}
          onChange={(on) => edit({ ...draft, notesEnabled: on })} label={t.notesInLauncher} />
      </Section>
      )}

      {(
      <Section c={c} title={t.commandsTitle} note={windows ? t.commandsWinNote : t.commandsMacNote}>
        {draft.commands.map((item, i) => (
          <div key={`command-${i}`} className={c.line}>
            {input(item.name, t.name, (v) => {
              const next = [...draft.commands];
              next[i] = { ...item, name: v };
              edit({ ...draft, commands: next });
            })}
            {input(item.keyword, t.keyword, (v) => {
              const next = [...draft.commands];
              next[i] = { ...item, keyword: v };
              edit({ ...draft, commands: next });
            })}
            {input(item.command, placeholders.command, (v) => {
              const next = [...draft.commands];
              next[i] = { ...item, command: v };
              edit({ ...draft, commands: next });
            }, 2)}
            {windows ? null : input(item.hotkey, t.hotkey, (v) => {
              const next = [...draft.commands];
              next[i] = { ...item, hotkey: v };
              edit({ ...draft, commands: next });
            })}
            <Button size="sm" variant="ghost" onClick={() => edit({ ...draft, commands: removeAt(draft.commands, i) })}>{t.remove}</Button>
          </div>
        ))}
        <Button size="sm" variant="secondary"
          onClick={() => edit({ ...draft, commands: [...draft.commands, { name: "", keyword: "", command: "", hotkey: "" }] })}>{t.addCommand}</Button>
      </Section>
      )}

      <div className={c.savebar}>
        <span className={c.sub} role="status">{dirty ? t.notSaved : t.listsSaved}</span>
        <Button size="sm" variant="secondary"
          disabled={!dirty
            || draft.shortcutAliases.some((_, i) => aliasProblem(t, draft.shortcutAliases, i) !== null)
            || draft.shortcutHotkeys.some((h) => hotkeyTakenBy(draft.shortcutHotkeys, h.shortcut, h.hotkey) !== null)}
          onClick={() => onSave({
            ...draft,
            shortcutAliases: draft.shortcutAliases.map((a) => ({ shortcut: a.shortcut.trim(), alias: a.alias.trim() })),
          })}>{t.saveLists}</Button>
      </div>
    </>
  );
}

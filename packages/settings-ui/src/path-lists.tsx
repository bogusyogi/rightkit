// Two stored lists of a desktop host: approved folders, chosen with the folder picker, and blocked apps, chosen with the
// app picker or dropped on the list. The host owns the pickers, the drop event and every word.
import { useEffect, useEffectEvent, useState } from "react";
import { Button } from "@rightkit/react-shell/react";
import { SettingRow } from "./primitives.js";
import { SettingsItem } from "./search.js";
import { asSettingList, listInShapeOf, type SetSetting, type SettingValues } from "./rows.js";

export interface PathListClassNames {
  row?: string;
  text?: string;
  sub?: string;
  control?: string;
  drop?: string;
  dropOver?: string;
}

function Entry({ value, onRemove, remove, c }: { value: string; onRemove: () => void; remove: string; c: PathListClassNames }) {
  return (
    <SettingsItem text={value} className={c.row}>
      <div className={c.text}><span className={c.sub} title={value}>{value}</span></div>
      <div className={c.control}>
        <Button size="sm" variant="ghost" onClick={onRemove}>{remove}</Button>
      </div>
    </SettingsItem>
  );
}

export function FolderListRows({ s, set, k, chooseFolder, labels, classNames: c = {} }: {
  s: SettingValues;
  set: SetSetting;
  k: string;
  chooseFolder: () => Promise<string | null>;
  labels: { approvedFolders: string; approvedFoldersNote: string; addFolder: string; remove: string };
  classNames?: PathListClassNames;
}) {
  if (!(k in s)) return null;
  const published = s[k];
  const list = asSettingList(published);
  const send = (next: string[]) => set(k, listInShapeOf(published, next));
  const add = () => {
    chooseFolder()
      .then((picked) => { if (picked && !list.includes(picked)) send([...list, picked]); })
      .catch(() => undefined);
  };
  return (
    <>
      <SettingRow className={c.row} label={labels.approvedFolders} description={labels.approvedFoldersNote}>
        <Button size="sm" variant="secondary" onClick={add}>{labels.addFolder}</Button>
      </SettingRow>
      {list.map((path) => (
        <Entry key={path} value={path} remove={labels.remove} c={c} onRemove={() => send(list.filter((p) => p !== path))} />
      ))}
    </>
  );
}

export interface PickedApp {
  id: string;
  name: string;
}

export interface FileDrop {
  type: "enter" | "over" | "leave" | "drop";
  paths?: string[];
}

export interface BlockedAppsClient {
  choose(): Promise<PickedApp | null>;
  identify(path: string): Promise<PickedApp>;
  /** Watch files dragged over the window; resolves to the stop. */
  onDragDrop(handler: (event: FileDrop) => void): Promise<() => void>;
}

export function BlockedAppsRows({ s, set, k, client, description, emptyHint, labels, classNames: c = {} }: {
  s: SettingValues;
  set: SetSetting;
  k: string;
  client: BlockedAppsClient;
  description: string;
  emptyHint: string;
  labels: { blockedApps: string; addApp: string; dropAppsHere: string; remove: string };
  classNames?: PathListClassNames;
}) {
  const [over, setOver] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const published = s[k];
  const list = asSettingList(published);
  const present = k in s;
  const listKey = list.join("\n");
  const send = (next: string[]) => set(k, listInShapeOf(published, next));
  const addPicked = (picked: PickedApp) => {
    setProblem(null);
    if (!list.some((id) => id.toLowerCase() === picked.id.toLowerCase())) send([...list, picked.id]);
  };
  const add = () => {
    client.choose()
      .then((picked) => { if (picked) addPicked(picked); })
      .catch((e) => setProblem(String(e)));
  };
  const dropped = useEffectEvent((paths: string[]) => {
    const known = listKey === "" ? [] : listKey.split("\n");
    Promise.all(paths.map((path) => client.identify(path).then((a) => a, (err) => String(err))))
      .then((found) => {
        const fresh = [...known];
        let failed: string | null = null;
        for (const item of found) {
          if (typeof item === "string") failed = item;
          else if (!fresh.some((id) => id.toLowerCase() === item.id.toLowerCase())) fresh.push(item.id);
        }
        setProblem(failed);
        if (fresh.length !== known.length) send(fresh);
      });
  });
  useEffect(() => {
    if (!present) return undefined;
    let stop: (() => void) | undefined;
    let gone = false;
    client
      .onDragDrop((e) => {
        if (e.type === "enter" || e.type === "over") setOver(true);
        else if (e.type === "leave") setOver(false);
        else if (e.type === "drop") {
          setOver(false);
          dropped(e.paths ?? []);
        }
      })
      .then((fn) => { if (gone) fn(); else stop = fn; })
      .catch(() => undefined);
    return () => { gone = true; stop?.(); };
  }, [present]);
  if (!present) return null;
  return (
    <>
      <SettingRow className={c.row} label={labels.blockedApps} description={description}>
        <Button size="sm" variant="secondary" onClick={add}>{labels.addApp}</Button>
      </SettingRow>
      <div className={over ? c.dropOver : c.drop} aria-label={labels.dropAppsHere}>
        {list.length === 0 && <span className={c.sub}>{emptyHint}</span>}
        {list.map((id) => (
          <Entry key={id} value={id} remove={labels.remove} c={c} onRemove={() => send(list.filter((p) => p !== id))} />
        ))}
        {problem && <span className={c.sub} role="alert">{problem}</span>}
      </div>
    </>
  );
}

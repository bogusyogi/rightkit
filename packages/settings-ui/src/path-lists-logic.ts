// The state of two stored lists of a desktop host: approved folders, chosen with the folder picker, and blocked apps, chosen
// with the app picker or dropped on the list. The host owns the pickers, the drop event and every word; the page that draws
// the lists lives in the host.
import { useEffect, useEffectEvent, useState } from "react";
import { asSettingList, listInShapeOf, type SetSetting, type SettingValues } from "./rows-logic.js";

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

/** The approved folders as published, and the picker that adds one. */
export function folderListState({ s, set, k, chooseFolder }: {
  s: SettingValues;
  set: SetSetting;
  k: string;
  chooseFolder: () => Promise<string | null>;
}) {
  const published = s[k];
  const list = asSettingList(published);
  const send = (next: string[]) => set(k, listInShapeOf(published, next));
  const add = () => {
    chooseFolder()
      .then((picked) => { if (picked && !list.includes(picked)) send([...list, picked]); })
      .catch(() => undefined);
  };
  const remove = (path: string) => send(list.filter((p) => p !== path));
  return { shown: k in s, list, add, remove };
}

/** The blocked apps as published, the picker that adds one, and the drop of app files on the list. */
export function useBlockedApps({ s, set, k, client }: {
  s: SettingValues;
  set: SetSetting;
  k: string;
  client: BlockedAppsClient;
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
  const remove = (id: string) => send(list.filter((p) => p !== id));
  return { shown: present, list, over, problem, add, remove };
}

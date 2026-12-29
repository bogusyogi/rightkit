// The state of two stored lists of a desktop host: approved folders, chosen with the folder picker, and blocked apps, chosen
// with the app picker or dropped on the list. The host owns the pickers, the drop event and every word; the page that draws
// the lists lives in the host.
import { useEffect, useRef, useState } from "react";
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

  const mountedRef = useRef(true);
  const workingListRef = useRef<string[]>(list);
  const syncedRef = useRef<{ k: string; listKey: string }>({ k, listKey });
  const latestRef = useRef({ set, k, published, client });

  const commitList = (mutate: (current: readonly string[]) => string[] | null) => {
    const current = workingListRef.current;
    const { set: write, k: key, published: shape } = latestRef.current;
    // Nothing to change, but the host never published the last write: send it again, or a failed save could not be retried.
    const unsaved = current.join("\n") !== asSettingList(shape).join("\n");
    const next = mutate(current) ?? (unsaved ? [...current] : null);
    if (!next) return;
    workingListRef.current = next;
    write(key, listInShapeOf(shape, next));
  };

  const addPicked = (picked: PickedApp) => {
    setProblem(null);
    commitList((current) =>
      current.some((id) => id.toLowerCase() === picked.id.toLowerCase()) ? null : [...current, picked.id],
    );
  };

  const handleDrop = (paths: string[]) => {
    const activeClient = latestRef.current.client;
    Promise.all(paths.map((path) => activeClient.identify(path).then((a) => a, (err) => String(err)))).then(
      (found) => {
        if (!mountedRef.current) return;
        let failed: string | null = null;
        const additions: string[] = [];
        for (const item of found) {
          if (typeof item === "string") failed = item;
          else additions.push(item.id);
        }
        setProblem(failed);
        if (additions.length === 0) return;
        commitList((current) => {
          const fresh = [...current];
          for (const nextId of additions) {
            if (!fresh.some((id) => id.toLowerCase() === nextId.toLowerCase())) fresh.push(nextId);
          }
          return fresh.length === current.length ? null : fresh;
        });
      },
    );
  };

  const droppedRef = useRef(handleDrop);

  useEffect(() => {
    latestRef.current = { set, k, published, client };
    droppedRef.current = handleDrop;
    if (syncedRef.current.k !== k || syncedRef.current.listKey !== listKey) {
      syncedRef.current = { k, listKey };
      workingListRef.current = list;
    }
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!present) return undefined;
    let stop: (() => void) | undefined;
    let gone = false;
    latestRef.current.client
      .onDragDrop((e) => {
        if (e.type === "enter" || e.type === "over") setOver(true);
        else if (e.type === "leave") setOver(false);
        else if (e.type === "drop") {
          setOver(false);
          droppedRef.current(e.paths ?? []);
        }
      })
      .then((fn) => { if (gone) fn(); else stop = fn; })
      .catch(() => undefined);
    return () => { gone = true; stop?.(); };
  }, [present]);

  const add = () => {
    latestRef.current.client
      .choose()
      .then((picked) => { if (mountedRef.current && picked) addPicked(picked); })
      .catch((e) => { if (mountedRef.current) setProblem(String(e)); });
  };

  const remove = (id: string) => {
    commitList((current) => {
      const next = current.filter((p) => p !== id);
      return next.length === current.length ? null : next;
    });
  };

  return { shown: present, list, over, problem, add, remove };
}

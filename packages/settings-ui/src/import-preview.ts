// Import of another app's settings: preview what was found, choose items, apply, undo. A conflicting item starts unchosen.
// The host reads and writes both stores and keeps what undo needs; the wording is the host's. Imports only `react`.
import { useCallback, useEffect, useRef, useState } from "react";
import { errText } from "./errors.js";

export interface ImportItem {
  id: string;
  conflict: boolean;
}

export interface ImportPreview<I extends ImportItem> {
  found: boolean;
  can_undo: boolean;
  items: I[];
  vocabulary: string[];
}

export interface ImportClient<P, R> {
  preview(): Promise<P>;
  apply(selection: { items: string[]; vocabulary: boolean }): Promise<R>;
  rollback(): Promise<unknown>;
}

export function useImportPreview<I extends ImportItem, P extends ImportPreview<I>, R>(
  client: ImportClient<P, R>,
  messages: { applied(result: R): string[]; undone(): string[] },
  onChanged: () => void,
) {
  const latest = useRef({ client, messages, onChanged });
  latest.current = { client, messages, onChanged };
  const [preview, setPreview] = useState<P | null>(null);
  const [chosen, setChosen] = useState<Record<string, boolean>>({});
  const [vocabulary, setVocabulary] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notes, setNotes] = useState<string[]>([]);

  const load = useCallback(() => {
    setBusy(true);
    latest.current.client.preview()
      .then(setPreview, (reason: unknown) => setError(errText(reason)))
      .finally(() => setBusy(false));
  }, []);

  useEffect(load, [load]);

  const picked = (item: I) => chosen[item.id] ?? !item.conflict;
  const act = (work: Promise<string[]>) => {
    setBusy(true);
    setError(null);
    setNotes([]);
    work
      .then(setNotes, (reason: unknown) => setError(errText(reason)))
      .finally(() => {
        latest.current.onChanged();
        load();
      });
  };

  return {
    preview,
    picked,
    choose: (id: string, on: boolean) => setChosen((c) => ({ ...c, [id]: on })),
    vocabulary,
    setVocabulary,
    busy,
    error,
    clearError: () => setError(null),
    notes,
    apply: () => {
      if (!preview) return;
      act(
        latest.current.client
          .apply({ items: preview.items.filter(picked).map((i) => i.id), vocabulary: vocabulary && preview.vocabulary.length > 0 })
          .then((result) => latest.current.messages.applied(result)),
      );
    },
    undo: () => act(latest.current.client.rollback().then(() => latest.current.messages.undone())),
  };
}

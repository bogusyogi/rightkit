import { useCallback, useEffect, useState } from "react";
import {
  createBot,
  deleteBot,
  exportBot,
  getBot,
  importBot,
  listBots,
  runBot,
  updateBot,
  type BotListItem,
  type BotProfileView,
} from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import { atLeastOne } from "@rightkit/agent-ui-core/lib/utils";
import { removeTrigger, toggleTriggerPaused } from "./botsTriggers.js";

export type TriggerKind = "cron" | "once" | "interval" | "monitor";

export function blankBot(): BotProfileView {
  return {
    schemaVersion: 1,
    id: "",
    name: "",
    version: 1,
    rolePack: "assistant",
    model: "catalog/default",
    instructions: "",
    browser: { mode: "disabled", allowNetwork: false },
    budget: {},
    verifier: { required: false },
    triggers: [],
    concurrency: "skip",
    concurrencyCap: 1,
    enabled: true,
  };
}

function triggerExpression(kind: TriggerKind, expression: string) {
  void kind;
  return expression.trim();
}

export interface BotsPaneLabels {
  loadFailed: string;
  loadOneFailed: string;
  actionFailed: (label: string) => string;
  requiredFields: string;
  save: string;
  create: string;
  saved: string;
  created: string;
  run: string;
  pause: string;
  enable: string;
  export: string;
  remove: string;
  import: string;
  submitted: (scheduleId: string) => string;
  enabled: string;
  paused: string;
  exported: string;
  removed: string;
  imported: string;
}

/** Bots pane behaviour: list, selected profile, drafts, triggers and guarded actions. */
export function useBotsPane({
  config,
  workspaceRoot,
  labels,
}: {
  config: DaemonConfig;
  workspaceRoot: string;
  /** Keep this object stable (module level): the loaders depend on it. */
  labels: BotsPaneLabels;
}) {
  const [bots, setBots] = useState<BotListItem[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [profile, setProfile] = useState<BotProfileView | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [importText, setImportText] = useState("");
  const [draft, setDraft] = useState<BotProfileView | null>(null);
  const [editingExisting, setEditingExisting] = useState(false);
  const [triggerKind, setTriggerKind] = useState<TriggerKind>("cron");
  const [triggerValue, setTriggerValue] = useState("");

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const rows = await listBots(config);
      setBots(rows);
      setSelectedId((current) =>
        current && rows.some((row) => row.id === current) ? current : (rows[0]?.id ?? null),
      );
    } catch (value) {
      setError(value instanceof Error ? value.message : labels.loadFailed);
    }
  }, [config, labels.loadFailed]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    if (!selectedId) {
      setProfile(null);
      return;
    }
    let cancelled = false;
    void getBot(config, selectedId)
      .then((next) => {
        if (!cancelled) setProfile(next);
      })
      .catch((value) => {
        if (!cancelled)
          setError(value instanceof Error ? value.message : labels.loadOneFailed);
      });
    return () => {
      cancelled = true;
    };
  }, [config, selectedId, labels.loadOneFailed]);

  const perform = async (label: string, action: () => Promise<void>) => {
    setBusy(label);
    setError(null);
    setNotice(null);
    try {
      await action();
    } catch (value) {
      setError(value instanceof Error ? value.message : labels.actionFailed(label));
    } finally {
      setBusy(null);
    }
  };

  const startCreate = () => {
    setDraft(blankBot());
    setEditingExisting(false);
    setTriggerValue("");
  };
  const startEdit = (target: BotProfileView) => {
    setDraft(target);
    setEditingExisting(true);
    setTriggerValue("");
  };
  const saveDraft = () =>
    void perform(editingExisting ? labels.save : labels.create, async () => {
      if (!draft) return;
      if (!draft.id.trim() || !draft.name.trim() || !draft.rolePack.trim() || !draft.model.trim()) {
        throw new Error(labels.requiredFields);
      }
      const next = { ...draft, id: draft.id.trim(), name: draft.name.trim() };
      const saved = editingExisting
        ? await updateBot(config, next, workspaceRoot)
        : await createBot(config, next, workspaceRoot);
      setDraft(null);
      await refresh();
      setSelectedId(saved.id);
      setProfile(saved);
      setNotice(
        editingExisting ? labels.saved : labels.created,
      );
    });

  const addTrigger = () => {
    if (!draft || !triggerValue.trim()) return;
    const trigger = {
      id: `${triggerKind}-${crypto.randomUUID()}`,
      schedule: triggerKind,
      expression: triggerExpression(triggerKind, triggerValue),
      paused: false,
    };
    setDraft({ ...draft, triggers: [...(draft.triggers ?? []), trigger] });
    setTriggerValue("");
  };

  const editDraft = (patch: Partial<BotProfileView>) => setDraft((current) => current && { ...current, ...patch });
  const setDraftConcurrencyCap = (text: string) => editDraft({ concurrencyCap: atLeastOne(text) });
  const toggleDraftTrigger = (triggerId: string) =>
    setDraft((current) => current && { ...current, triggers: toggleTriggerPaused(current.triggers, triggerId) });
  const removeDraftTrigger = (triggerId: string) =>
    setDraft((current) => current && { ...current, triggers: removeTrigger(current.triggers, triggerId) });

  const runNow = (target: BotProfileView) =>
    void perform(labels.run, async () => {
      const result = await runBot(config, target.id, workspaceRoot);
      setNotice(labels.submitted(result.scheduleId));
    });
  const toggleEnabled = (target: BotProfileView) =>
    void perform(target.enabled ? labels.pause : labels.enable, async () => {
      const next = await updateBot(config, { ...target, enabled: !target.enabled }, workspaceRoot);
      setProfile(next);
      setNotice(next.enabled ? labels.enabled : labels.paused);
    });
  const copyExport = (target: BotProfileView) =>
    void perform(labels.export, async () => {
      const value = await exportBot(config, target.id);
      await navigator.clipboard.writeText(JSON.stringify(value, null, 2));
      setNotice(labels.exported);
    });
  const remove = (target: BotProfileView) =>
    void perform(labels.remove, async () => {
      await deleteBot(config, target.id, workspaceRoot);
      setProfile(null);
      setSelectedId(null);
      await refresh();
      setNotice(labels.removed);
    });
  const importPaused = () =>
    void perform(labels.import, async () => {
      const imported = await importBot(config, importText);
      setImportText("");
      await refresh();
      setSelectedId(imported.id);
      setNotice(labels.imported);
    });

  return {
    bots,
    selectedId,
    setSelectedId,
    profile,
    busy,
    error,
    notice,
    importText,
    setImportText,
    draft,
    setDraft,
    editDraft,
    setDraftConcurrencyCap,
    toggleDraftTrigger,
    removeDraftTrigger,
    editingExisting,
    startCreate,
    startEdit,
    canRun: Boolean(profile?.enabled) && !busy,
    canAddTrigger: Boolean(triggerValue.trim()),
    canImport: Boolean(importText.trim()) && !busy,
    /** A saved bot keeps its id. */
    isFieldLocked: (field: string) => editingExisting && field === "id",
    triggerKind,
    setTriggerKind,
    triggerValue,
    setTriggerValue,
    refresh,
    perform,
    saveDraft,
    addTrigger,
    runNow,
    toggleEnabled,
    copyExport,
    remove,
    importPaused,
    setProfile,
    setNotice,
  };
}

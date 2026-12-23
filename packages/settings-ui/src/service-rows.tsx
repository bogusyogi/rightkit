// Rows about the host's own services: the search field over a settings page, a background process that can be retried,
// the device paste target, a stored history that can be cleared, and the updates rows. The host owns the commands and words.
import { useEffect, useState, type RefObject } from "react";
import { Button, ConfirmDialog, Input, Select } from "@rightkit/react-shell/react";
import { SettingRow } from "./primitives.js";
import { useSearchKeys, useSettingsSearchField, type SearchKeyOptions } from "./search.js";


export function SettingsSearchBar({ text, setText, input, findShortcut, labels, classNames: c = {} }: {
  text: string;
  setText: (text: string) => void;
  input: RefObject<HTMLInputElement | null>;
  findShortcut: NonNullable<SearchKeyOptions["findShortcut"]>;
  labels: { searchSettings: string; buttonClear: string; noSettingMatches: (query: string) => string };
  classNames?: { bar?: string; input?: string; none?: string };
}) {
  const field = useSettingsSearchField({ query: text, setQuery: setText });
  useSearchKeys({ inputRef: input, query: text, setQuery: setText, findShortcut, escapeClears: "unless-in-input-or-dialog" });
  return (
    <>
      <div className={c.bar} role="search">
        <Input ref={input} type="search" className={c.input} aria-label={labels.searchSettings} placeholder={labels.searchSettings}
          value={field.value} onChange={field.onChange} />
        {text !== "" && <Button size="sm" variant="ghost" onClick={() => { field.clear(); input.current?.focus(); }}>{labels.buttonClear}</Button>}
      </div>
      {field.active && field.count === 0 && (
        <div className={c.none} role="status">{labels.noSettingMatches(text.trim())}</div>
      )}
    </>
  );
}

export interface ProcessLabels {
  processRunning: string;
  processStarting: string;
  processRestarting: string;
  processNotInstalled: string;
  processEngineStarting: string;
  processEngineDown: string;
  processLatched: (detail: string) => string;
  processStalled: (detail: string) => string;
  processPaused: (detail: string) => string;
  buttonRestartEngine: string;
  buttonRetry: string;
}

/** A status of `latched:`, `stalled:` or `paused:` plus a detail offers the retry. */
export function ProcessRow({ label, status, onRetry, labels: t, className }: {
  label: string;
  status: string;
  onRetry: () => void;
  labels: ProcessLabels;
  className?: string;
}) {
  const latched = status.startsWith("latched:");
  const stalled = status.startsWith("stalled:");
  const paused = status.startsWith("paused:");
  const words: Record<string, string> = {
    running: t.processRunning, starting: t.processStarting, restarting: t.processRestarting, "not installed": t.processNotInstalled,
    "engine starting": t.processEngineStarting, "engine down": t.processEngineDown,
  };
  return (
    <SettingRow className={className} label={label}
      description={latched ? t.processLatched(status.slice("latched:".length)) : stalled ? t.processStalled(status.slice("stalled:".length)) : paused ? t.processPaused(status.slice("paused:".length)) : words[status] ?? status}>
      {latched || stalled || paused ? <Button size="sm" variant="secondary" onClick={onRetry}>{stalled || paused ? t.buttonRestartEngine : t.buttonRetry}</Button> : null}
    </SettingRow>
  );
}

export function DeviceTargetRow({ value, onChange, devices: read, labels: t, className }: {
  value: string;
  onChange: (deviceId: string) => void;
  devices: () => Promise<{ deviceId: string; name?: string }[]>;
  labels: { defaultPasteAutomatic: string; labelDefaultPaste: string; noteDefaultPaste: string };
  className?: string;
}) {
  const [devices, setDevices] = useState<{ deviceId: string; name?: string }[]>([]);
  useEffect(() => {
    let live = true;
    read().then((found) => { if (live) setDevices(found); }).catch(() => {});
    return () => { live = false; };
  }, []);
  const known = devices.some((d) => d.deviceId === value);
  const options = [
    { value: "", label: t.defaultPasteAutomatic },
    ...devices.map((d) => ({ value: d.deviceId, label: d.name || d.deviceId })),
    ...(value && !known ? [{ value, label: value }] : []),
  ];
  return (
    <SettingRow className={className} label={t.labelDefaultPaste} description={t.noteDefaultPaste}>
      <Select label={t.labelDefaultPaste} value={value} onChange={onChange} options={options} />
    </SettingRow>
  );
}

export interface ClearHistoryLabels {
  itemSingular: string;
  itemPlural: string;
  sizeMB: (amount: string) => string;
  sizeUnderOne: string;
  labelClearClipboard: string;
  noteClearClipboard: (summary: string) => string;
  clearSummary: (items: string, size: string) => string;
  buttonClearDots: string;
  dialogClearClipboardTitle: string;
  clearConfirmDescription: (items: string) => string;
  buttonDelete: string;
}

/** A stored history: how much it holds, and a button that empties it after a confirmation. */
export function ClearHistoryRow({ count, bytes, onClear, labels: t, className }: {
  count: number;
  bytes: number;
  onClear: () => void;
  labels: ClearHistoryLabels;
  className?: string;
}) {
  const [confirm, setConfirm] = useState(false);
  const items = `${count} ${count === 1 ? t.itemSingular : t.itemPlural}`;
  const size = t.sizeMB(bytes < 1024 * 1024 && bytes > 0 ? t.sizeUnderOne : (bytes / (1024 * 1024)).toFixed(bytes < 10 * 1024 * 1024 ? 1 : 0));
  return (
    <>
      <SettingRow className={className} label={t.labelClearClipboard} description={t.noteClearClipboard(t.clearSummary(items, size))}>
        <Button size="sm" variant="secondary" disabled={count === 0} onClick={() => setConfirm(true)}>{t.buttonClearDots}</Button>
      </SettingRow>
      {confirm && (
        <ConfirmDialog
          title={t.dialogClearClipboardTitle}
          description={t.clearConfirmDescription(items)}
          confirmLabel={t.buttonDelete}
          onConfirm={() => { setConfirm(false); onClear(); }}
          onCancel={() => setConfirm(false)}
        />
      )}
    </>
  );
}

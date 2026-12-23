import { useEffect, useMemo, useState } from "react";
import { documentFormatEntries } from "@rightkit/document-core/documents/documentFormats";
import {
  fileAssociationStatus,
  inTauri,
  openFileAssociationSettings,
  setFileAssociationDefaults,
} from "@rightkit/document-core/state/tauriBridge";
import type {
  FileAssociationFormatStatus,
  FileAssociationStatus,
} from "@rightkit/document-core/state/tauriBridge";
import { isMac, isWindows } from "@rightkit/document-core/platform";

/** The formats offered for default-app ownership, in display order. The host words their names. */
export const SUPPORTED_ASSOCIATION_FORMAT_IDS = [
  "md",
  "mdx",
  "txt",
  "pdf",
  "html",
  "docx",
  "image",
] as const;

export type AssociationFormatId = (typeof SUPPORTED_ASSOCIATION_FORMAT_IDS)[number];

const supportedFormatIds: readonly string[] = SUPPORTED_ASSOCIATION_FORMAT_IDS;

/** Default-app ownership exists on macOS and Windows, inside the native webview only. */
export function fileAssociationsAvailable(): boolean {
  return (isMac() || isWindows()) && inTauri();
}

/** Extensions come exclusively from shared/document_formats.tsv via canonical entries. */
export function extensionsForFormat(formatId: string): string[] {
  return documentFormatEntries
    .filter((entry) => entry.format === formatId)
    .map((entry) => `.${entry.extension}`);
}

export function formatExtensionPreview(formatId: string): string {
  return extensionsForFormat(formatId).join(", ");
}

export function toggleFormatSelection(
  selected: string[],
  formatId: string,
  checked: boolean,
): string[] {
  const next = new Set(selected);
  if (checked) next.add(formatId);
  else next.delete(formatId);
  return supportedFormatIds.filter((id) => next.has(id));
}

export function allFormatsSelected(selected: string[]): boolean {
  return supportedFormatIds.every((id) => selected.includes(id));
}

export function selectedFormatsVerified(
  status: FileAssociationStatus | null,
  selected: string[],
): boolean {
  if (!status || selected.length === 0) return false;
  const byId = new Map(status.formats.map((format) => [format.formatId, format]));
  return selected.every((id) => byId.get(id)?.allSet === true);
}

export function formatStatus(
  status: FileAssociationStatus | null,
  formatId: string,
): FileAssociationFormatStatus | undefined {
  return status?.formats.find((format) => format.formatId === formatId);
}

/** Who owns one format: the host, the host for some of its types, or another app. */
export type FormatOwnership =
  | { kind: "host" }
  | { kind: "partial"; preferred: number; total: number }
  | { kind: "other" };

export function formatOwnershipState(status: FileAssociationFormatStatus): FormatOwnership {
  if (status.allSet) return { kind: "host" };
  const preferred = status.handlers.filter((handler) => handler.hostIsPreferred).length;
  if (preferred > 0) return { kind: "partial", preferred, total: status.handlers.length };
  return { kind: "other" };
}

/** `notApproved`: the re-read status does not show every selected format as set. */
export type FileAssociationError = { kind: "notApproved" } | { kind: "failed"; message: string };

export function useFileAssociationsModel() {
  const [status, setStatus] = useState<FileAssociationStatus | null>(null);
  const [selected, setSelected] = useState<string[]>(() => [...supportedFormatIds]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<FileAssociationError | null>(null);
  const [windowsSettingsOpened, setWindowsSettingsOpened] = useState(false);
  const mac = isMac();
  const windows = isWindows();
  const available = (mac || windows) && inTauri();
  const allSelected = allFormatsSelected(selected);
  const extensionCounts = useMemo(
    () =>
      new Map<string, number>(
        SUPPORTED_ASSOCIATION_FORMAT_IDS.map((id) => [id, extensionsForFormat(id).length]),
      ),
    [],
  );
  const extensionCount = useMemo(
    () => Array.from(extensionCounts.values()).reduce((sum, count) => sum + count, 0),
    [extensionCounts],
  );

  useEffect(() => {
    if (!available) return;
    let cancelled = false;
    const refresh = () => {
      void fileAssociationStatus()
        .then((next) => {
          if (!cancelled) setStatus(next);
        })
        .catch(() => {
          /* surfaced by explicit action */
        });
    };
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", refresh);
    };
  }, [available]);

  const apply = async () => {
    if (selected.length === 0) return;
    setBusy(true);
    setError(null);
    setWindowsSettingsOpened(false);
    try {
      await setFileAssociationDefaults(selected);
      // Re-query source of truth rather than trusting write result.
      const next = await fileAssociationStatus();
      setStatus(next);
      if (!selectedFormatsVerified(next, selected)) {
        setError({ kind: "notApproved" });
      }
    } catch (e) {
      setError({ kind: "failed", message: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  const openWindowsSettings = async () => {
    setBusy(true);
    setError(null);
    setWindowsSettingsOpened(false);
    try {
      await openFileAssociationSettings([...supportedFormatIds]);
      setWindowsSettingsOpened(true);
    } catch (e) {
      setError({ kind: "failed", message: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  const verified = selectedFormatsVerified(status, selected);

  const selectAll = (checked: boolean) => setSelected(checked ? [...supportedFormatIds] : []);
  const toggleFormat = (formatId: string, checked: boolean) =>
    setSelected(toggleFormatSelection(selected, formatId, checked));

  return {
    mac,
    available,
    status,
    selected,
    busy,
    error,
    windowsSettingsOpened,
    allSelected,
    extensionCounts,
    extensionCount,
    verified,
    selectAll,
    toggleFormat,
    apply,
    openWindowsSettings,
  };
}

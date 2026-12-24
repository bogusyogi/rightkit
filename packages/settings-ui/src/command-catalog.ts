// The spoken-command catalogue of a dictation host: loading it with its state, splitting it by category, and searching it.
// The commands, the category names and every word are the host's. Imports only `react`.
import { useEffect, useMemo } from "react";
import { errText } from "./errors.js";
import { useHostRead } from "./host-read.js";

export interface CommandEntry {
  category: string;
  description: string;
  phrases: string[];
}

export interface CommandCatalogClient {
  entries(): Promise<CommandEntry[]>;
  /** The system's own shortcuts, on a platform that has them. */
  shortcuts?(): Promise<string[]>;
}

const NONE: CommandEntry[] = [];

/** The entries whose category, description or phrases hold the query; all of them for an empty one. */
export function searchCommands(entries: readonly CommandEntry[], query: string): readonly CommandEntry[] {
  const q = query.trim().toLowerCase();
  return q ? entries.filter((e) => `${e.category} ${e.description} ${e.phrases.join(" ")}`.toLowerCase().includes(q)) : entries;
}

/** Keep `client` the same object between renders. `actions` holds every entry outside the two named categories. */
export function useCommandCatalog(client: CommandCatalogClient, categories: { control: string; inline: string }) {
  const { control, inline } = categories;
  const catalog = useHostRead(client.entries, { describe: errText });
  const system = useHostRead(client.shortcuts ?? (async () => []), { describe: errText });
  const loadCatalog = catalog.load;
  const loadSystem = system.load;
  useEffect(() => { void loadCatalog(); }, [loadCatalog]);
  useEffect(() => { if (client.shortcuts) void loadSystem(); }, [client, loadSystem]);

  const failed = catalog.error !== null;
  const entries = failed || !catalog.value ? NONE : catalog.value;
  const sections = useMemo(() => ({
    control: entries.filter((e) => e.category === control),
    inline: entries.filter((e) => e.category === inline),
    actions: entries.filter((e) => e.category !== control && e.category !== inline),
  }), [entries, control, inline]);

  const status: "loading" | "ready" | "error" = catalog.loading || (!failed && !catalog.value) ? "loading" : failed ? "error" : "ready";
  return {
    ...sections,
    status,
    error: catalog.error,
    load: () => void loadCatalog(),
    shortcuts: system.value === null && system.error === null ? null : { names: system.value ?? [], error: system.error ?? "" },
  };
}

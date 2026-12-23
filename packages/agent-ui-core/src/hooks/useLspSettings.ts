import { useCallback, useRef, useState } from "react";
import { getLspStatus, saveLspConfig } from "../lib/daemon.js";
import {
  lspDraftFromStatus,
  lspRepeatedLanguage,
  lspServersToAllow,
  lspServersToSave,
  sameLspEntries,
} from "../lib/lspSettings.js";
import type { DaemonConfig, LspServerDraft, LspSettingsSave, LspStatusView } from "../lib/types.js";

interface UseLspSettingsOptions {
  config: DaemonConfig | null;
  workspaceRoot: string;
  formatError: (error: unknown, fallback: string) => string;
  onStatus: (status: string) => void;
}

export function useLspSettings({
  config,
  workspaceRoot,
  formatError,
  onStatus,
}: UseLspSettingsOptions) {
  const [lspStatus, setLspStatus] = useState<LspStatusView | null>(null);
  const [lspDraft, setLspDraft] = useState<LspServerDraft[]>([]);
  const [lspActionPending, setLspActionPending] = useState<string | null>(null);
  const [lspError, setLspError] = useState<string | null>(null);

  const root = workspaceRoot.trim();
  // The workspace on screen. An answer for an earlier one is dropped, and what was shown for it is
  // never sent for the present one.
  const currentRoot = useRef(root);
  const shownRoot = useRef<string | null>(null);
  if (currentRoot.current !== root) currentRoot.current = root;
  // Counts loads and saves, so an answer that a later one overtook is dropped.
  const turn = useRef(0);
  const saving = useRef<Promise<unknown> | null>(null);

  const loadLsp = useCallback(async () => {
    const mine = ++turn.current;
    shownRoot.current = null;
    setLspStatus(null);
    setLspDraft([]);
    setLspError(null);
    if (!config || !root) return;
    try {
      await saving.current;
      const next = await getLspStatus(config, root);
      if (currentRoot.current !== root || turn.current !== mine) return;
      shownRoot.current = root;
      setLspStatus(next);
      setLspDraft(lspDraftFromStatus(next));
    } catch (err) {
      if (currentRoot.current !== root || turn.current !== mine) return;
      const message = formatError(err, "LSP failed");
      setLspError(message);
      onStatus(message);
    }
  }, [config, formatError, onStatus, root]);

  const send = useCallback(
    async (change: LspSettingsSave, pending: string, done: string): Promise<LspStatusView | null> => {
      if (!config || !root || !lspStatus || shownRoot.current !== root) {
        onStatus("LSP config needs an active workspace");
        return null;
      }
      if (saving.current) return null;
      const mine = ++turn.current;
      const overtaken = () => currentRoot.current !== root || turn.current !== mine;
      const fail = (message: string) => {
        setLspError(message);
        onStatus(message);
        return null;
      };
      const run = async (): Promise<LspStatusView | null> => {
        if (change.servers) {
          const now = await getLspStatus(config, root);
          if (overtaken()) return null;
          if (!sameLspEntries(lspStatus, now)) {
            setLspStatus(now);
            setLspDraft((draft) => [...lspDraftFromStatus(now), ...draft.filter((server) => server.typed)]);
            return fail("lsp.json changed since it was shown. It is shown anew, with the rows you added.");
          }
        }
        const next = await saveLspConfig(config, root, change);
        if (overtaken()) return null;
        setLspStatus(next);
        onStatus(done);
        return next;
      };
      setLspActionPending(pending);
      setLspError(null);
      const work = run().catch((err) => (overtaken() ? null : fail(formatError(err, "LSP save failed"))));
      saving.current = work;
      const answer = await work;
      saving.current = null;
      setLspActionPending(null);
      return answer;
    },
    [config, formatError, lspStatus, onStatus, root],
  );

  const saveLsp = useCallback(async () => {
    const servers = lspServersToSave(lspDraft);
    const repeated = lspRepeatedLanguage(servers);
    if (repeated) {
      const message = `Only one server for each language: ${repeated} is there twice.`;
      setLspError(message);
      onStatus(message);
      return;
    }
    const next = await send({ servers }, "save", "LSP config saved");
    if (next) setLspDraft(lspDraftFromStatus(next));
  }, [lspDraft, onStatus, send]);

  const allowLspServer = useCallback(
    async (language: string) => {
      if (!lspStatus) return;
      await send({ servers: lspServersToAllow(lspStatus, language) }, "allow", "Language server allowed");
    },
    [lspStatus, send],
  );

  const allowDiscoveredLsp = useCallback(
    async (allow: boolean) => {
      await send(
        { allowDiscovered: allow },
        "allow",
        allow ? "Language servers allowed in this project" : "Language servers stopped for this project",
      );
    },
    [send],
  );

  return {
    lspStatus,
    lspDraft,
    lspActionPending,
    lspError,
    setLspDraft,
    loadLsp,
    saveLsp,
    allowLspServer,
    allowDiscoveredLsp,
  };
}

export type UseLspSettingsReturn = ReturnType<typeof useLspSettings>;

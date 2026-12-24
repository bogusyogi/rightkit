// Behaviour of agent settings, without markup: pair, set a profile, revoke, give a file, clear
// exports, read the activity log. Pairing is always read-only; allowing a send profile, revoking,
// clearing and giving a file each ask first. The pairing key never reaches this hook.

import { useCallback, useEffect, useRef, useState } from "react";
import type { ChangeEvent } from "react";
import { useAppStore } from "@rightkit/mail-ui/store/index";
import {
  agentAuditList,
  agentClearExports,
  agentImportFile,
  agentLabelDrafts,
  agentPair,
  agentRevoke,
  agentSetLabelDrafts,
  agentSetProfile,
  agentsList,
  type AgentAuditRow,
  type AgentProfile,
  type AgentRow,
} from "@rightkit/mail-ui/lib/ipc";
import { showDialog } from "@rightkit/mail-ui/hooks/dialog";
import { AGENT_EXPORT_DIR_MAX, AGENT_EXPORT_FILE_MAX, AGENT_FILE_MAX, fileToBase64 } from "../lib/agentFile.js";
import { agentScopes } from "../lib/agentWire.js";
import { agentAuditEntry, agentLabels, type AgentLabels } from "../lib/agentLabels.js";

const PAGE = 50;

const PROFILES = ["read_only", "draft", "send_with_approval"] as const satisfies readonly AgentProfile[];

function isProfile(p: string): p is AgentProfile {
  return (PROFILES as readonly string[]).includes(p);
}

function profileOf(p: string): AgentProfile {
  return isProfile(p) ? p : "read_only";
}

/** `rightkit-agent-gateway` refuses a longer name (registry.rs, `create_agent`). */
const AGENT_NAME_MAX = 80;
function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function when(ms: number): string {
  return new Date(ms).toLocaleString();
}

export function useAgentsSettingsModel(o: { labels?: Partial<AgentLabels> } = {}) {
  const labels = agentLabels(o.labels);
  // Loads when the mail store's settings tab is "diagnostics", where agent settings live.
  const active = useAppStore((s) => s.settingsTab === "diagnostics");
  const setErr = useAppStore((s) => s.setErr);
  const accounts = useAppStore((s) => s.accounts);
  const [agents, setAgents] = useState<AgentRow[]>([]);
  const [rows, setRows] = useState<AgentAuditRow[]>([]);
  const [more, setMore] = useState(false);
  const [name, setName] = useState("");
  const [chosen, setChosen] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  // Read by actions that resume after a confirm dialog, where the rendered `busy` is out of date.
  const inFlight = useRef(false);
  const [labelDrafts, setLabelDrafts] = useState(false);
  const [exportNote, setExportNote] = useState("");
  const [fileNote, setFileNote] = useState("");
  const fileInputRef = useRef<HTMLInputElement>(null);
  // The agent the open file dialog is for; set by the click, never by the file.
  const fileFor = useRef<AgentRow | null>(null);

  const reload = useCallback(async () => {
    try {
      const [list, page, label] = await Promise.all([agentsList(), agentAuditList(PAGE), agentLabelDrafts()]);
      setAgents(list);
      setLabelDrafts(label);
      setRows(page);
      setMore(page.length === PAGE);
    } catch (e) {
      setErr(errorText(e));
    }
  }, [setErr]);

  useEffect(() => {
    if (active) void reload();
  }, [active, reload]);

  const loadMore = async () => {
    const last = rows[rows.length - 1];
    if (!last) return;
    try {
      const page = await agentAuditList(PAGE, last.id);
      // A second click, or a reload meanwhile, asked for this page too: it is added once, after the row it follows.
      setRows((r) => (r[r.length - 1]?.id === last.id ? [...r, ...page] : r));
      setMore(page.length === PAGE);
    } catch (e) {
      setErr(errorText(e));
    }
  };

  // One guarded action: skips while busy (checked here, after any dialog), reports failures, then reloads.
  const act = async (fn: () => Promise<void>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
    await reload();
  };

  const confirm = async (message: string) => (await showDialog({ kind: "confirm", message })) === "ok";

  const canPair = !busy && Boolean(name.trim()) && chosen.length > 0;
  const pair = () =>
    !name.trim() || chosen.length === 0
      ? Promise.resolve()
      : act(async () => {
          await agentPair(name.trim(), chosen);
          setName("");
          setChosen([]);
        });

  const revoke = async (agent: AgentRow) => {
    if (busy || !(await confirm(labels.confirmRevoke(agent.name)))) return;
    await act(() => agentRevoke(agent.id));
  };

  const changeProfile = async (agent: AgentRow, profile: AgentProfile) => {
    if (busy) return;
    if (
      profile === "send_with_approval" &&
      !(await confirm(labels.confirmSendProfile(agent.name, labels.sendNotice)))
    ) {
      await reload();
      return;
    }
    await act(async () => {
      await agentSetProfile(agent.id, profile);
    });
  };

  const changeLabelDrafts = (enabled: boolean) =>
    act(async () => {
      await agentSetLabelDrafts(enabled);
      setLabelDrafts(enabled);
    });

  const clearExports = async () => {
    if (busy || !(await confirm(labels.confirmClearExports))) return;
    await act(async () => {
      const n = await agentClearExports();
      setExportNote(labels.exportsCleared(n));
    });
  };

  const pickFile = (a: AgentRow) => {
    fileFor.current = a;
    fileInputRef.current?.click();
  };

  const giveFile = async (file: File | undefined) => {
    const agent = fileFor.current;
    fileFor.current = null;
    if (!file || !agent || busy) return;
    if (file.size > AGENT_FILE_MAX) {
      setErr(labels.fileTooLarge);
      return;
    }
    if (!(await confirm(labels.confirmGiveFile(agent.name, file.name)))) return;
    await act(async () => {
      const done = await agentImportFile(agent.id, file.name, await fileToBase64(file));
      setFileNote(
        done.extension_blocked
          ? labels.fileSavedBlocked(done.name, agent.name)
          : labels.fileSaved(done.name, agent.name),
      );
    });
  };

  const onFileChosen = (e: ChangeEvent<HTMLInputElement>) => {
    const f = e.target.files?.[0];
    e.target.value = "";
    void giveFile(f);
  };

  const toggle = (id: string) => setChosen((c) => (c.includes(id) ? c.filter((x) => x !== id) : [...c, id]));

  return {
    busy,
    description: agents.length === 0 ? labels.noAgents : labels.agentsDescription,
    profiles: PROFILES.map((value) => ({
      value,
      label: labels.profiles[value],
    })),
    agents: agents.map((a) => {
      const revoked = Boolean(a.revoked_at);
      const scopes = agentScopes(a);
      return {
        id: a.id,
        name: a.name,
        revoked,
        /** False for a revoked agent: draw no controls. */
        canManage: !revoked,
        tone: revoked ? ("neutral" as const) : ("ok" as const),
        searchText: labels.agentSearchText(a.name, scopes),
        status: a.revoked_at ? labels.revoked(when(a.revoked_at)) : labels.active,
        scopes,
        scopesText: scopes.join(", ") || labels.noAccounts,
        profile: profileOf(a.profile),
        sendNotice: !revoked && a.profile === "send_with_approval" ? labels.sendNotice : null,
        /** Null for a revoked agent: it offers no controls. */
        /** Takes a select's raw value; anything that is not a profile is ignored. */
        setProfile: revoked
          ? null
          : (profile: string) => {
              if (isProfile(profile)) void changeProfile(a, profile);
            },
        /** Opens the file picker; null unless this agent may make drafts. */
        giveFile: !revoked && a.profile !== "read_only" ? () => pickFile(a) : null,
        revoke: revoked ? null : () => void revoke(a),
      };
    }),
    /** Draw one hidden file input with this ref and handler; an agent's `giveFile` opens it. */
    fileInput: { ref: fileInputRef, onChange: onFileChosen },
    /** Result of the last file given, or empty. */
    fileNote,
    labelDrafts,
    setLabelDrafts: (enabled: boolean) => void changeLabelDrafts(enabled),
    /** Result of the last clear, or empty. */
    exportNote,
    clearExports: () => void clearExports(),
    /** The file limits, in whole megabytes: one exported file, one agent's exports, one file given to an agent. */
    limits: {
      exportFileMb: AGENT_EXPORT_FILE_MAX / (1024 * 1024),
      exportDirMb: AGENT_EXPORT_DIR_MAX / (1024 * 1024),
      attachFileMb: AGENT_FILE_MAX / (1024 * 1024),
    },
    pairing: {
      name,
      setName,
      accounts: accounts.map((acct) => ({
        id: acct.id,
        searchText: labels.accountSearchText(acct.id),
        chosen: chosen.includes(acct.id),
        toggle: () => toggle(acct.id),
      })),
      /** The most characters an agent name may have, as the agent registry checks it. */
      nameMaxLength: AGENT_NAME_MAX,
      canPair,
      pair: () => void pair(),
    },
    audit: {
      entries: rows.map(agentAuditEntry),
      /** The rows as the app service returned them. */
      rows,
      emptyText: rows.length === 0 ? labels.noActivity : undefined,
      more,
      loadMore: () => void loadMore(),
    },
  };
}

export type AgentsSettingsModel = ReturnType<typeof useAgentsSettingsModel>;

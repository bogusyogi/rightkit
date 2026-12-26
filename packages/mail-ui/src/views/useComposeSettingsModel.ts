import type { AppState } from "../store/types.js";
import { cancelOutbox, listOutbox, outboxSendAgain, setSignature } from "../lib/ipc/compose.js";
import { setPref } from "../lib/preferences.js";

/** A queued send's state: `scheduled` with its send time, or the row's own status (queued, failed, …). */
export type OutboxState = { kind: "scheduled"; sendAt: number } | { kind: "status"; status: string };

/** Compose settings state & actions, without presentation. */
export function useComposeSettingsModel(useStore: <T>(selector: (state: AppState) => T) => T) {
  const activeAccount = useStore((s) => s.activeAccount);
  const outbox = useStore((s) => s.outbox);
  const setOutbox = useStore((s) => s.setOutbox);
  const setErr = useStore((s) => s.setErr);
  const signature = useStore((s) => s.signature);
  const setSignatureState = useStore((s) => s.setSignatureState);
  const aliases = useStore((s) => s.aliases);
  const sigAlias = useStore((s) => s.sigAlias);
  const setSigAlias = useStore((s) => s.setSigAlias);
  const aliasSigs = useStore((s) => s.aliasSigs);
  const setAliasSigs = useStore((s) => s.setAliasSigs);
  const snippets = useStore((s) => s.snippets);
  const setSnippets = useStore((s) => s.setSnippets);
  const setAccountSigs = useStore((s) => s.setAccountSigs);
  const snipName = useStore((s) => s.snipName);
  const snipBody = useStore((s) => s.snipBody);
  const setSnipName = useStore((s) => s.setSnipName);
  const setSnipBody = useStore((s) => s.setSnipBody);
  const aliasKey = sigAlias || aliases[0]?.email || "";

  const cancelQueuedSend = (id: string) => {
    void cancelOutbox(id).then(() => listOutbox().then(setOutbox)).catch((e) => setErr(String(e)));
  };
  const sendQueuedAgain = (id: string) => {
    // A failed try changes the row too, so the list is read again either way.
    void outboxSendAgain(id)
      .catch((e) => setErr(String(e)))
      .then(() => listOutbox().then(setOutbox))
      .catch((e) => setErr(String(e)));
  };
  const saveSignature = () => {
    if (!activeAccount) return;
    setAccountSigs((prev) => ({ ...prev, [activeAccount]: signature }));
    void setSignature(activeAccount, signature).catch((e) => setErr(String(e)));
  };
  const saveAliasSignature = (text: string) => {
    const next = { ...aliasSigs, [aliasKey]: text };
    setAliasSigs(next);
    setPref("aliasSigs", next);
  };
  const persistSnippets = (next: typeof snippets) => {
    setSnippets(next);
    setPref("snippets", next);
  };
  const deleteSnippet = (index: number) => persistSnippets(snippets.filter((_, i) => i !== index));
  const addSnippet = () => {
    if (!snipName.trim() || !snipBody.trim()) return;
    persistSnippets([...snippets, { name: snipName.trim(), body: snipBody }]);
    setSnipName("");
    setSnipBody("");
  };
  const outboxRows = outbox.map((o) => {
    const state: OutboxState =
      o.status === "scheduled" && o.send_at
        ? { kind: "scheduled", sendAt: o.send_at }
        : { kind: "status", status: o.status };
    return {
      id: o.id,
      accountId: o.account_id,
      state,
      /** The row's own status, "scheduled" included: for search text. */
      status: o.status,
      /** What the row is called: the host words a scheduled send, given its local date and time;
       *  any other row shows its status. */
      label: (scheduled: (when: string) => string): string =>
        state.kind === "scheduled" ? scheduled(new Date(state.sendAt).toLocaleString()) : state.status,
      /** Failed with every attempt used: only "Send again" sends it. */
      givenUp: o.given_up,
    };
  });
  return {
    activeAccount, outbox, outboxRows, signature, setSignatureState, aliases, aliasKey, setSigAlias,
    /** True when there is more than one From address, so a signature per address makes sense. */
    hasAliasChoice: aliases.length > 1,
    aliasSignature: aliasSigs[aliasKey] ?? "", snippets, snipName, snipBody, setSnipName,
    setSnipBody, cancelQueuedSend, sendQueuedAgain, saveSignature, saveAliasSignature, deleteSnippet, addSnippet,
  };
}

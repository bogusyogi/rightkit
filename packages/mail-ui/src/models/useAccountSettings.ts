// Connected accounts: display name and colour, re-authorise, remove, connect.
import { relativeTimeFrom } from "@rightkit/platform-ui";
import { useAppStore } from "../store/index.js";
import { addAccount, listAccounts, reauthAccount, removeAccount, setAccountDisplay } from "../lib/ipc.js";
import { initialOf, unreadFor } from "../lib/mail.js";
import { mailLabels } from "../lib/host.js";
import { showDialog } from "../hooks/dialog.js";

export interface AccountSettingsOptions {
  /** Six-digit hex colour for an account that has none, and for a colour field that cannot show the current value. */
  fallbackColor: string;
  /** Whether this build has the API keys page. Default false. */
  keysPage?: boolean;
}

/** What an account row says about its last sync. `shortError` is `error` cut for a one-line row. */
export type AccountSyncState =
  | { kind: "failed"; error: string; shortError: string }
  | { kind: "synced"; lastSync: string }
  | { kind: "never" };

/** Which empty state the accounts list shows. Only `none` shows nothing while accounts exist. */
export type AccountsEmptyState =
  | { kind: "none" }
  | { kind: "no-accounts" }
  | { kind: "needs-credentials" }
  | { kind: "needs-install" };

export function useAccountSettings({ fallbackColor, keysPage = false }: AccountSettingsOptions) {
  const accounts = useAppStore((s) => s.accounts);
  const acctEdit = useAppStore((s) => s.acctEdit);
  const busy = useAppStore((s) => s.busy);
  const clientIdSet = useAppStore((s) => s.clientIdSet);
  const clientSecretSet = useAppStore((s) => s.clientSecretSet);
  const counts = useAppStore((s) => s.counts);
  const run = useAppStore((s) => s.run);
  const setAccounts = useAppStore((s) => s.setAccounts);
  const setAcctEdit = useAppStore((s) => s.setAcctEdit);
  const setErr = useAppStore((s) => s.setErr);
  const showUndo = useAppStore((s) => s.showUndo);

  async function save(id: string) {
    const edit = acctEdit[id];
    const a = accounts.find((x) => x.id === id);
    const name = (edit?.name ?? a?.display_name ?? "").trim();
    const color = edit?.color ?? a?.color ?? fallbackColor;
    if (!name) {
      setErr(mailLabels().accountNameEmpty);
      return;
    }
    try {
      await setAccountDisplay(id, name, color);
      const accs = await listAccounts();
      setAccounts(accs);
      setAcctEdit((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
      showUndo(mailLabels().accountUpdated, [], "");
    } catch (e) {
      setErr(String(e));
    }
  }

  const hasCredentials = clientIdSet && clientSecretSet;
  const emptyState: AccountsEmptyState =
    accounts.length > 0
      ? { kind: "none" }
      : hasCredentials
        ? { kind: "no-accounts" }
        : keysPage
          ? { kind: "needs-credentials" }
          : { kind: "needs-install" };
  return {
    /** Both Google client credentials are stored, so an account can be connected. */
    hasCredentials,
    /** Which empty state the list shows; `none` while there are accounts. */
    emptyState,
    /** The row that opens API keys: credentials are missing and this build has the keys page. */
    credentialsRow: !hasCredentials && keysPage,
    accounts: accounts.map((a) => {
      const name = acctEdit[a.id]?.name ?? a.display_name;
      const color = acctEdit[a.id]?.color ?? a.color;
      // Busy state is per account, so only the row whose action is running shows progress.
      const reauthKey = `reauth:${a.id}`;
      const removeKey = `remove:${a.id}`;
      return {
        id: a.id,
        /** The edited value until it is saved. */
        name,
        color,
        initial: initialOf(name),
        /** A value a colour input accepts. */
        pickerColor: /^#[0-9a-fA-F]{6}$/.test(color) ? color : fallbackColor,
        unread: unreadFor(counts, a.id),
        lastError: a.last_error,
        /** Relative time of the last sync, or null when it never ran. */
        lastSync: a.last_sync_at ? relativeTimeFrom(a.last_sync_at) : null,
        /** The last sync's state: a failure wins over a time. */
        sync: a.last_error
          ? { kind: "failed" as const, error: a.last_error, shortError: a.last_error.slice(0, 90) }
          : a.last_sync_at
            ? { kind: "synced" as const, lastSync: relativeTimeFrom(a.last_sync_at) }
            : { kind: "never" as const },
        setName: (value: string) => setAcctEdit((p) => ({ ...p, [a.id]: { name: value, color } })),
        setColor: (value: string) => setAcctEdit((p) => ({ ...p, [a.id]: { name, color: value } })),
        save: () => save(a.id),
        reauth: {
          disabled: !!busy,
          busy: busy === reauthKey,
          run: () => run(reauthKey, () => reauthAccount(a.id)),
        },
        remove: {
          disabled: !!busy,
          busy: busy === removeKey,
          /** Asks first. */
          async run() {
            if ((await showDialog({ kind: "confirm", message: mailLabels().accountRemoveConfirm(a.id) })) !== "ok") return;
            run(removeKey, () => removeAccount(a.id));
          },
        },
      };
    }),
    /** Null until the credentials are stored. */
    connect: hasCredentials
      ? { disabled: !!busy && busy !== "sync", busy: busy === "connect", run: () => run("connect", addAccount) }
      : null,
  };
}

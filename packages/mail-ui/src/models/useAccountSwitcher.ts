// Account choice, unread and error state per account, and per-account notification mute.
import { useAppStore } from "../store/index.js";
import { initialOf, unreadFor } from "../lib/mail.js";
import { setPref } from "../lib/preferences.js";

/** The unread badge of an account: none while it has an error, and none at zero. */
function badgeCount(unread: number, error: string | null): number | undefined {
  return error || unread <= 0 ? undefined : unread;
}

export function useAccountSwitcher() {
  const accounts = useAppStore((s) => s.accounts);
  const activeAccount = useAppStore((s) => s.activeAccount);
  const counts = useAppStore((s) => s.counts);
  const open = useAppStore((s) => s.switcherOpen);
  const setSwitcherOpen = useAppStore((s) => s.setSwitcherOpen);
  const setActiveAccount = useAppStore((s) => s.setActiveAccount);
  const setOpenThread = useAppStore((s) => s.setOpenThread);
  const notifyAccounts = useAppStore((s) => s.notifyAccounts);
  const setNotifyAccounts = useAppStore((s) => s.setNotifyAccounts);
  const setSettingsTab = useAppStore((s) => s.setSettingsTab);
  const setView = useAppStore((s) => s.setView);

  const active = accounts.find((a) => a.id === activeAccount) ?? null;

  // Stay in the current app when switching; swap the account and drop any open thread that
  // belonged to the old one.
  function pick(id: string) {
    setActiveAccount(id);
    setSwitcherOpen(false);
    setOpenThread(null);
  }
  function toggleMute(id: string) {
    const next = { ...notifyAccounts, [id]: notifyAccounts[id] === false };
    setNotifyAccounts(next);
    setPref("notifyAccounts", next);
  }

  return {
    active: active && { id: active.id, name: active.display_name, color: active.color, initial: initialOf(active.display_name) },
    disabled: accounts.length === 0,
    open: open && accounts.length > 0,
    toggle: () => setSwitcherOpen((o) => !o),
    close: () => setSwitcherOpen(false),
    /** Connecting, signing in again and removing live on the Accounts settings tab: close and go there. */
    addAccount() {
      setSwitcherOpen(false);
      setSettingsTab("accounts");
      setView("settings");
    },
    accounts: accounts.map((a) => ({
      id: a.id,
      name: a.display_name,
      color: a.color,
      initial: initialOf(a.display_name),
      active: a.id === activeAccount,
      error: a.last_error,
      unread: unreadFor(counts, a.id),
      /** The unread count to show, or undefined: an account error takes the place of the count, and zero is not shown. */
      badge: badgeCount(unreadFor(counts, a.id), a.last_error),
      muted: notifyAccounts[a.id] === false,
      pick: () => pick(a.id),
      toggleMute: () => toggleMute(a.id),
    })),
  };
}

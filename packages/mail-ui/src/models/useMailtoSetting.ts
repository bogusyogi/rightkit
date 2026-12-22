// The "open mailto links" choice (Windows). The registration itself is the state: the shell writes it
// only when asked, and removes only this program's own.
import { useEffect, useState } from "react";
import { mailtoSet, mailtoStatus, type MailtoOwner } from "../lib/ipc.js";
import { useAppStore } from "../store/index.js";

export function useMailtoSetting() {
  const setErr = useAppStore((s) => s.setErr);
  const [owner, setOwner] = useState<MailtoOwner>("unsupported");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    mailtoStatus()
      .then(setOwner)
      .catch((e) => setErr(String(e)));
  }, [setErr]);

  /** `confirmReplace` is asked before another program's registration is written over. */
  async function set(on: boolean, confirmReplace: () => Promise<boolean>) {
    if (busy) return;
    setBusy(true);
    try {
      let replace = false;
      if (on && (await mailtoStatus()) === "other") {
        replace = await confirmReplace();
        if (!replace) return;
      }
      setOwner(await mailtoSet(on, replace));
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  }

  return { supported: owner !== "unsupported", on: owner === "ours", busy, set };
}

// The state of the card that asks the owner to confirm an action with the device check or a PIN: the PIN being typed,
// whether the host offers a typed PIN at all, and which of the four cards applies. The host draws the card, owns the
// wording, the checks and every command.
import { useEffect, useState } from "react";

export type OwnerPinView = "waiting" | "unoffered" | "setPin" | "enter";

/** The card for the current state: waiting on the device check, no PIN offered, no PIN set yet, or the PIN prompt. */
export function ownerPinView({ waiting, offered, pinSet }: { waiting?: boolean; offered: boolean; pinSet?: boolean | null }): OwnerPinView {
  if (waiting) return "waiting";
  if (!offered) return "unoffered";
  if (pinSet === false) return "setPin";
  return "enter";
}

/** The typed-PIN state of the card. `pinOffered` is asked once on mount. */
export function useOwnerPinEntry(pinOffered: () => Promise<boolean>) {
  const [pin, setPin] = useState("");
  const [settingPin, setSettingPin] = useState(false);
  const [offered, setOffered] = useState(true);
  useEffect(() => {
    let live = true;
    void pinOffered().then((yes) => { if (live) setOffered(yes); });
    return () => { live = false; };
  }, []);
  /** Hands back what was typed and clears the field. */
  const take = (): string => {
    const typed = pin;
    setPin("");
    return typed;
  };
  return { pin, setPin, settingPin, setSettingPin, offered, take };
}

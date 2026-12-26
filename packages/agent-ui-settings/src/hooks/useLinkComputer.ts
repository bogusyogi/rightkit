import { useState } from "react";
import { licenseErrorMessage } from "@rightkit/agent-ui-core/state/license";
import { releasePlatform } from "@rightkit/agent-ui-core/state/platform";
import { redeemWindowsLinkCode } from "@rightkit/agent-ui-core/state/proBridge";

/**
 * Redeems the one-time code an entitled Apple device shows. `visible` is false
 * off Windows, and once a license is active unless this session just linked.
 */
export function useLinkComputer(active: boolean, failedLabel = "Could not link this computer") {
  const platform = releasePlatform();
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [linked, setLinked] = useState(false);

  const link = async () => {
    const trimmed = code.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError(null);
    try {
      await redeemWindowsLinkCode(trimmed);
      setCode("");
      setLinked(true);
    } catch (err) {
      setError(licenseErrorMessage(err, failedLabel));
    } finally {
      setBusy(false);
    }
  };

  return {
    visible: platform === "windows" && (!active || linked),
    code,
    setCode: (value: string) => setCode(value.toUpperCase()),
    busy,
    error,
    linked,
    link,
    canLink: !busy && Boolean(code.trim()),
  };
}

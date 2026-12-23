import { useReducer, useState } from "react";
import { deriveUpdateOverlay, createUpdateConsent } from "@rightkit/app-update";
import { updateOverlayText } from "@rightkit/app-update/react";
import { useUpdateStatus } from "@rightkit/agent-ui-hooks/hooks/useUpdateStatus";
import { isLicensed, licenseClient, type LicenseView } from "@rightkit/agent-ui-core/state/license";
import { notifyProBridgeAfterActivation, suppressProBridgeConsumption } from "@rightkit/agent-ui-core/state/proBridge";
import type { UpdateState } from "@rightkit/agent-ui-core/state/updates";

/** Client and callbacks for the licence section. */
export function licenseBridgeOptions(onActivationFailure: () => void = () => undefined) {
  return {
    client: licenseClient,
    // Suppress bridge consumption before the seat is freed, so a launch cannot re-activate this device.
    beforeDeactivate: () => suppressProBridgeConsumption(true),
    // Best effort: a bridge failure never affects the licence.
    onChange: (view: LicenseView | null) => {
      if (isLicensed(view)) void notifyProBridgeAfterActivation().catch(() => onActivationFailure());
    },
  };
}

/** Update controls of the licence pane. Installing needs its own approval through the consent controller. */
export function useLicenseUpdates({
  license,
  actionPending,
  updateState,
  onInstallUpdate,
}: {
  license: LicenseView | null;
  actionPending: "check" | "install" | null;
  updateState: UpdateState;
  onInstallUpdate: () => void | Promise<void>;
}) {
  const active = isLicensed(license);
  const updateModel = deriveUpdateOverlay(useUpdateStatus());
  const updateTitle = updateOverlayText(updateModel).title;
  const [consent] = useState(() => createUpdateConsent());
  const [, rerender] = useReducer((n: number) => n + 1, 0);
  const requestInstall = () => {
    consent.request("install");
    rerender();
  };
  const allowInstall = async () => {
    await consent.allowOnce(() => onInstallUpdate());
    rerender();
  };
  const denyInstall = () => {
    consent.deny();
    rerender();
  };
  const features = license?.features ?? [];
  const busy = actionPending !== null;
  const canInstall =
    !busy &&
    (updateState === "patch-available" || updateState === "update-available" || updateState === "restart-required");
  return {
    active,
    updateTitle,
    consentState: consent.state(),
    requestInstall,
    allowInstall,
    denyInstall,
    features,
    busy,
    canInstall,
  };
}

import { useCallback, useEffect, useState } from "react";

export interface DeviceScopeGrant {
  workspaceId: string;
  scopes: string[];
}

export interface DeviceRecord {
  id: string;
  name: string;
  pairedAtMs: number;
  lastSeenAtMs: number | null;
  scopes: DeviceScopeGrant[];
}

export interface PairingInvitation {
  pairingId: string;
  invitation: string;
  shortCode: string;
  expiresAtMs: number;
}

export interface PairingDecision {
  pairingId: string;
  state: "pending" | "approved" | "declined" | "expired";
}

export interface DevicesPanelClient {
  list(): Promise<DeviceRecord[]>;
  rename(deviceId: string, name: string): Promise<DeviceRecord>;
  revoke(deviceId: string): Promise<void>;
  beginPairing(): Promise<PairingInvitation>;
  decidePairing(pairingId: string, approve: boolean): Promise<PairingDecision>;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function useDevicesPanel(client: DevicesPanelClient) {
  const [devices, setDevices] = useState<DeviceRecord[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [revokeArmedId, setRevokeArmedId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [invitation, setInvitation] = useState<PairingInvitation | null>(null);
  const [decision, setDecision] = useState<PairingDecision["state"] | null>(null);

  const refresh = useCallback(async () => {
    try {
      setDevices(await client.list());
      setLoadError(null);
    } catch (error) {
      setLoadError(errorText(error));
    }
  }, [client]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setActionError(null);
    try {
      await action();
      await refresh();
    } catch (error) {
      setActionError(errorText(error));
    } finally {
      setBusy(false);
    }
  };

  const commitRename = (device: DeviceRecord) =>
    run(async () => {
      await client.rename(device.id, renameValue.trim());
      setRenamingId(null);
    });

  const revoke = (device: DeviceRecord) =>
    run(async () => {
      await client.revoke(device.id);
      setRevokeArmedId(null);
    });

  const beginPairing = () =>
    run(async () => {
      setDecision(null);
      setInvitation(await client.beginPairing());
    });

  const decide = (approve: boolean) => {
    if (!invitation) return;
    const pairingId = invitation.pairingId;
    return run(async () => {
      const decision = await client.decidePairing(pairingId, approve);
      setDecision(decision.state);
      if (decision.state !== "pending") setInvitation(null);
    });
  };

  const startRename = (device: DeviceRecord) => {
    setRenamingId(device.id);
    setRenameValue(device.name);
  };

  const cancelRename = () => setRenamingId(null);

  const toggleRevokeArm = (device: DeviceRecord) =>
    setRevokeArmedId(revokeArmedId === device.id ? null : device.id);

  return {
    devices,
    loadError,
    busy,
    renamingId,
    renameValue,
    setRenameValue,
    revokeArmedId,
    actionError,
    invitation,
    decision,
    startRename,
    cancelRename,
    commitRename,
    toggleRevokeArm,
    revoke,
    beginPairing,
    decide,
  };
}

export const DEVICE_NAME_MAX_LENGTH = 64;

export function canSaveDeviceName(name: string, busy: boolean): boolean {
  return !busy && Boolean(name.trim());
}

/** Local time of a device event, or null when it has not happened. */
export function formatDeviceTime(ms: number | null): string | null {
  return ms === null ? null : new Date(ms).toLocaleString();
}

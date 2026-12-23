import { isTauriHost } from "@rightkit/agent-ui-core/lib/daemon";
import { useConnectionProfilesStore } from "@rightkit/agent-ui-core/state/connectionProfiles";
import { hasProviderCredential } from "../useDaemonConnection.js";

/** True on a desktop host with a ready engine and no provider key or usable connection profile. */
export function useProviderKeyMissing(
  engineReady: boolean,
  providerKeyStatuses: Parameters<typeof hasProviderCredential>[0],
) {
  const hasUsableConnection = useConnectionProfilesStore((state) =>
    state.profiles.some((profile) => profile.credentialConfigured || profile.state === "ready"),
  );
  return Boolean(
    isTauriHost() &&
      engineReady &&
      providerKeyStatuses.length > 0 &&
      !hasProviderCredential(providerKeyStatuses) &&
      !hasUsableConnection,
  );
}

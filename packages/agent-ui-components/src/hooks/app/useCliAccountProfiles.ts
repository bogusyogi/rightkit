import { useCallback, useEffect, useState } from "react";
import {
  listCliAccountProfiles,
  loginCliProvider,
  type CliAccountProfileView,
} from "@rightkit/agent-ui-core/lib/daemon/config-host";

/** Account profiles of every given CLI provider, reloaded each time `active` turns on. */
export function useCliAccountProfiles(providerIds: readonly string[], active: boolean) {
  const [cliAccountProfiles, setCliAccountProfiles] = useState<CliAccountProfileView[]>([]);

  const refreshCliAccountProfiles = useCallback(async () => {
    try {
      const profiles = await Promise.all(
        providerIds.map((provider) => listCliAccountProfiles(provider).catch(() => [])),
      );
      setCliAccountProfiles(profiles.flat());
    } catch (error) {
      console.warn("Unable to load CLI account profiles", error);
    }
  }, [providerIds]);

  useEffect(() => {
    if (active) void refreshCliAccountProfiles();
  }, [active, refreshCliAccountProfiles]);

  const onLoginCliProvider = async (provider: string) => {
    try {
      await loginCliProvider(provider);
      await refreshCliAccountProfiles();
    } catch (error) {
      console.warn(`Unable to sign in with ${provider}`, error);
    }
  };

  return { cliAccountProfiles, onLoginCliProvider };
}

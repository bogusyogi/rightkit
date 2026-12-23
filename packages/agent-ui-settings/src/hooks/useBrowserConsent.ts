import { useCallback, useEffect, useState, type FormEvent } from "react";
import { requestDaemonApi } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export type BrowserConsentSources = {
  defaultBrowser: string;
  supported: boolean;
  profiles: { dirName: string; displayName: string }[];
};

export type BrowserConsentReceipt = {
  id: string;
  browser: string;
  profile: string;
  domains: string[] | null;
  grantedAtMs: number;
  expiresAtMs: number | null;
  revokedAtMs: number | null;
  active: boolean;
};

export type BrowserConsentList = {
  consents: BrowserConsentReceipt[];
  broken: { path: string; error: string }[];
};

/** Consent always names a profile and at least one domain. */
export function canGrantBrowserConsent(form: { profile: string; domains: string[]; pending: boolean }): boolean {
  return !form.pending && Boolean(form.profile) && form.domains.length > 0;
}

export function useBrowserConsent(
  config: DaemonConfig | null | undefined,
  messages: { loadFailed: string; grantFailed: string; revokeFailed: string },
) {
  const [consents, setConsents] = useState<BrowserConsentList>({ consents: [], broken: [] });
  const [sources, setSources] = useState<BrowserConsentSources | null>(null);
  const [profile, setProfile] = useState("");
  const [domains, setDomains] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const loadFailed = messages.loadFailed;

  const refresh = useCallback(async () => {
    if (!config) return;
    try {
      const nextSources = await requestDaemonApi<BrowserConsentSources>(config, "getBrowserConsentSources");
      setSources(nextSources);
      setProfile((current) =>
        nextSources.profiles.some((p) => p.dirName === current)
          ? current
          : (nextSources.profiles[0]?.dirName ?? ""),
      );
      const list = await requestDaemonApi<BrowserConsentList>(config, "getBrowserConsents");
      setConsents(list);
    } catch (err) {
      setError(err instanceof Error ? err.message : loadFailed);
    }
  }, [config, loadFailed]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const domainList = domains
    .split(",")
    .map((d) => d.trim())
    .filter((d) => d.length > 0);

  const canGrant = Boolean(config && sources) && canGrantBrowserConsent({ profile, domains: domainList, pending });

  const grant = async (event: FormEvent) => {
    event.preventDefault();
    if (!config || !sources || !canGrant) return;
    setPending(true);
    setError(null);
    try {
      await requestDaemonApi(config, "postBrowserConsents", {
        body: { browser: sources.defaultBrowser, profile, domains: domainList },
      });
      setDomains("");
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : messages.grantFailed);
    } finally {
      setPending(false);
    }
  };

  const revoke = async (receipt: BrowserConsentReceipt) => {
    if (!config) return;
    setError(null);
    try {
      await requestDaemonApi(config, "postBrowserConsentsByIdRevoke", {
        pathParams: { id: receipt.id },
        body: {},
      });
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : messages.revokeFailed);
    }
  };

  const receipts = [...consents.consents].sort((a, b) => b.grantedAtMs - a.grantedAtMs);

  return {
    sources,
    receipts,
    broken: consents.broken,
    profile,
    setProfile,
    domains,
    setDomains,
    domainList,
    canGrant,
    pending,
    error,
    grant,
    revoke,
  };
}

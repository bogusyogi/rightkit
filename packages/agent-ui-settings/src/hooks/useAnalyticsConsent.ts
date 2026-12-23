import { useState } from "react";
import type { AnalyticsProjection } from "@rightkit/agent-ui-core/lib/analytics/analyticsProjection";
import { readAnalyticsConsent, writeAnalyticsConsent } from "@rightkit/agent-ui-core/lib/analytics/analyticsProjection";

export interface AnalyticsConsentOptions {
  projection?: AnalyticsProjection;
  initialEnabled?: boolean;
  onChange?: (enabled: boolean) => void;
}

/** The usage-sharing switch: the projection owns the stored choice when there is one. */
export function useAnalyticsConsent({ projection, initialEnabled, onChange }: AnalyticsConsentOptions) {
  const [enabled, setEnabled] = useState(
    () => initialEnabled ?? projection?.enabled ?? readAnalyticsConsent(),
  );
  const update = (next: boolean) => {
    setEnabled(next);
    projection?.setEnabled(next);
    if (!projection) writeAnalyticsConsent(next);
    onChange?.(next);
  };
  return { enabled, update };
}

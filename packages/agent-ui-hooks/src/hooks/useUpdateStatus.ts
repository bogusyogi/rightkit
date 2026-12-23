import { useSyncExternalStore } from "react";
import type { AutoUpdateStatus } from "@rightkit/app-update";
import { getUpdateStatus, subscribeUpdateStatus } from "@rightkit/agent-ui-core/state/updates";

export function useUpdateStatus(): AutoUpdateStatus {
  return useSyncExternalStore(subscribeUpdateStatus, getUpdateStatus, getUpdateStatus);
}

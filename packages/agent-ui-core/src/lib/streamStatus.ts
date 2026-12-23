export type NativeStreamState = "unknown" | "connected" | "reconnecting" | "failed";

export interface NativeStreamStatus {
  sessionId: string;
  state: Exclude<NativeStreamState, "unknown">;
  httpStatus?: number;
  attempt: number;
}

export const RECONNECT_NOTICE_AFTER_FAILURES = 2;

export function shouldShowStreamReconnecting(status: NativeStreamStatus): boolean {
  return status.state !== "connected" && status.attempt >= RECONNECT_NOTICE_AFTER_FAILURES;
}

export function historyPollWanted(state: NativeStreamState): boolean {
  return state !== "connected";
}

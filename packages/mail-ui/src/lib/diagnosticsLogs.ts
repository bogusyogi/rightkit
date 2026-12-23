// The Settings · Diagnostics logs client: the telemetry writer, with the support bundle collected over this
// app's IPC once the writer's queue is flushed. Clear is the writer's own: it cancels the flush timer, drops
// the queued events and then calls `rightkit_logs_clear`, so nothing buffered is written back after the clear.
import { RIGHTKIT_LOGS_COLLECT_COMMAND, type LogsClient } from "@rightkit/logs";
import { logs } from "./telemetry.js";
import { invoke } from "./ipc/invoke.js";

export const diagnosticsLogs: LogsClient = {
  ...logs,
  async collectDiagnostics<T = unknown>() {
    await logs.flush();
    return invoke<T>(RIGHTKIT_LOGS_COLLECT_COMMAND);
  },
};

import { useState } from "react";
import type { ExecutionProcessLogs, ExecutionProcessRow } from "@rightkit/agent-ui-core/lib/types";

/** State of the execution terminal: processes, the selected one, its logs and the input line. */
export function useTerminalPanelState() {
  const [terminalProcesses, setTerminalProcesses] = useState<ExecutionProcessRow[]>([]);
  const [selectedTerminalProcessId, setSelectedTerminalProcessId] = useState<string | null>(null);
  const [terminalLogs, setTerminalLogs] = useState<ExecutionProcessLogs | null>(null);
  const [terminalInput, setTerminalInput] = useState("");
  const [terminalLoading, setTerminalLoading] = useState(false);
  const [terminalError, setTerminalError] = useState<string | null>(null);
  const [terminalActionPending, setTerminalActionPending] = useState<string | null>(null);
  return {
    terminalProcesses,
    setTerminalProcesses,
    selectedTerminalProcessId,
    setSelectedTerminalProcessId,
    terminalLogs,
    setTerminalLogs,
    terminalInput,
    setTerminalInput,
    terminalLoading,
    setTerminalLoading,
    terminalError,
    setTerminalError,
    terminalActionPending,
    setTerminalActionPending,
  };
}

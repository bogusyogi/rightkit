// Which remote-access switches hang on which: a switch whose need is off cannot be changed. Pure; imports only types.
import type { SettingValues } from "./rows-logic.js";

/** A switch that needs another one besides the tools switch. */
const ALSO_NEEDS: Readonly<Record<string, string>> = {
  remoteTermStanding: "remoteTerminals",
  remoteClipboard: "remoteScreenDisclosure",
  remoteScreenObserve: "remoteScreenDisclosure",
  remoteScreenAct: "remoteScreenDisclosure",
  remoteFormFill: "remoteScreenAct",
};

/** Settings of the group that hang on no switch. */
const FREE: ReadonlySet<string> = new Set(["remoteTools", "remoteReadOnly", "chatUnlock"]);

/** True when `key` cannot be changed: remote tools are off, or the switch it also needs is. */
export function remoteSwitchBlocked(s: SettingValues, key: string): boolean {
  if (FREE.has(key)) return false;
  const also = ALSO_NEEDS[key];
  return !s.remoteTools || (also !== undefined && !s[also]);
}

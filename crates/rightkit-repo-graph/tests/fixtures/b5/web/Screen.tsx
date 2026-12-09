import { invoke } from "@tauri-apps/api/core";
import { Panel } from "./Panel";

export function Screen() {
  void invoke("get_status");
  return <Panel />;
}

import { defineTauriCommands } from "@rightkit/tauri";
import { invoke } from "./tauriHost.js";
import type { CliAccountProfileView } from "../lib/daemon/config-host.js";
import type { WorkspaceMention } from "../lib/daemon/workspace-health.js";
import type { DictationAvailability } from "../lib/voice/dictation.js";
import type { LicenseView } from "../state/license.js";
import type { CompetingResults } from "../lib/types/execution.js";
import type { DeviceRecord, PairingDecision, PairingInvitation } from "../lib/types/remote-core.js";

export interface DaemonLaunchInfo {
  url: string;
  token: string;
  databasePath: string;
}

export interface CliLoginResult {
  providerId: string;
  profileId: string;
  status: "started" | "signed_in" | "failed";
  observedAt: string;
}

export interface GitBranches {
  current: string;
  branches: string[];
}

export interface GitBranchSwitch extends GitBranches {
  switched: boolean;
  dirty: boolean;
  message: string;
}

export interface AppCommands {
  start_daemon(): Promise<DaemonLaunchInfo>;
  restart_daemon(): Promise<DaemonLaunchInfo>;
  list_cli_account_profiles(args: { provider: string }): Promise<CliAccountProfileView[]>;
  login_cli_provider(args: { provider: string; label?: string | null }): Promise<CliLoginResult>;
  get_username(): Promise<string>;
  get_git_branches(args: { workspaceRoot: string }): Promise<GitBranches>;
  switch_git_branch(args: {
    workspaceRoot: string;
    branch: string;
    allowDirty?: boolean;
  }): Promise<GitBranchSwitch>;
  search_workspace_mentions(args: {
    workspaceRoot: string;
    query: string;
    kind?: string;
    limit?: number;
  }): Promise<WorkspaceMention[]>;
  onboarding_state(): Promise<{ complete: boolean }>;
  reopen_onboarding(): Promise<void>;
  complete_onboarding(): Promise<unknown>;
  shell_ready(): Promise<unknown>;
  pro_bridge_suppress_consumption(args: { suppressed: boolean }): Promise<unknown>;
  pro_bridge_after_activation(): Promise<unknown>;
  license_windows_link_redeem(args: {
    code: string;
    deviceLabel: string | null;
  }): Promise<LicenseView>;
  voice_availability(): Promise<DictationAvailability>;
  voice_dictation_start(): Promise<void>;
  /** Resolves to the transcribed text. */
  voice_dictation_stop(): Promise<string>;
  voice_dictation_cancel(): Promise<void>;
  voice_open_mic_settings(): Promise<void>;
  devices_list(): Promise<DeviceRecord[]>;
  devices_rename(args: { deviceId: string; name: string }): Promise<DeviceRecord>;
  devices_revoke(args: { deviceId: string }): Promise<void>;
  devices_pairing_begin(): Promise<PairingInvitation>;
  devices_pairing_decide(args: { pairingId: string; approve: boolean }): Promise<PairingDecision>;
  orchestration_competing_results(args: { taskId: string }): Promise<CompetingResults>;
}

export const commands = defineTauriCommands<AppCommands>({
  invoke,
  mapError: (error) => error,
  commands: {
    start_daemon: true,
    restart_daemon: true,
    list_cli_account_profiles: true,
    login_cli_provider: true,
    get_username: true,
    get_git_branches: true,
    switch_git_branch: true,
    search_workspace_mentions: true,
    onboarding_state: true,
    reopen_onboarding: true,
    complete_onboarding: true,
    shell_ready: true,
    pro_bridge_suppress_consumption: true,
    pro_bridge_after_activation: true,
    license_windows_link_redeem: "rightkit_license_link_redeem",
    voice_availability: true,
    voice_dictation_start: true,
    voice_dictation_stop: true,
    voice_dictation_cancel: true,
    voice_open_mic_settings: true,
    devices_list: true,
    devices_rename: true,
    devices_revoke: true,
    devices_pairing_begin: true,
    devices_pairing_decide: true,
    orchestration_competing_results: true,
  },
});

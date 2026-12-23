import { create } from "zustand";

import {
  getRemoteChannels,
  getTelegramStatus,
  getTelegramTest,
  getTelegramUsers,
} from "../lib/daemon.js";
import type {
  DaemonConfig,
  RemoteChannelsSnapshot,
  TelegramRemoteStatus,
  TelegramRemoteTest,
  TelegramRemoteUsers,
} from "../lib/types.js";
import { messageOf } from "../lib/utils.js";

export type TelegramRead = "status" | "test" | "channels" | "users";

/** Telegram / remote-channels settings: status, test, users, channel snapshot. */
export type TelegramStoreState = {
  status: TelegramRemoteStatus | null;
  test: TelegramRemoteTest | null;
  users: TelegramRemoteUsers | null;
  remoteChannels: RemoteChannelsSnapshot | null;
  statusLoading: boolean;
  usersLoading: boolean;
  statusError: string | null;
  usersError: string | null;
  /** What each read last threw; its earlier value is kept. Gone once that read succeeds. */
  failures: Partial<Record<TelegramRead, unknown>>;
  loadStatus: (config: DaemonConfig | null) => Promise<void>;
  loadUsers: (config: DaemonConfig | null) => Promise<void>;
  /** Forgets everything and drops the answers still on their way. */
  reset: () => void;
};

const EMPTY = {
  status: null,
  test: null,
  users: null,
  remoteChannels: null,
  statusLoading: false,
  usersLoading: false,
  statusError: null,
  usersError: null,
  failures: {},
};

const valueOr = <T>(result: PromiseSettledResult<T>, earlier: T | null): T | null =>
  result.status === "fulfilled" ? result.value : earlier;

const failureOf = (result: PromiseSettledResult<unknown>): unknown =>
  result.status === "rejected" ? result.reason : undefined;

export const useTelegramStore = create<TelegramStoreState>((set) => {
  let statusRun = 0;
  let usersRun = 0;
  return {
    ...EMPTY,

    async loadStatus(config) {
      if (!config) return;
      const run = ++statusRun;
      set({ statusLoading: true, statusError: null });
      const [status, test, channels] = await Promise.allSettled([
        getTelegramStatus(config),
        getTelegramTest(config),
        getRemoteChannels(config),
      ]);
      if (run !== statusRun) return;
      const messages = [status, test, channels].flatMap((result) =>
        result.status === "rejected" ? [messageOf(result.reason, "Telegram status failed")] : [],
      );
      set((state) => ({
        status: valueOr(status, state.status),
        test: valueOr(test, state.test),
        remoteChannels: valueOr(channels, state.remoteChannels),
        failures: {
          ...state.failures,
          status: failureOf(status),
          test: failureOf(test),
          channels: failureOf(channels),
        },
        statusError: [...new Set(messages)].join(" · ") || null,
        statusLoading: false,
      }));
    },

    async loadUsers(config) {
      if (!config) return;
      const run = ++usersRun;
      set({ usersLoading: true, usersError: null });
      const [users] = await Promise.allSettled([getTelegramUsers(config)]);
      if (run !== usersRun) return;
      set((state) => ({
        users: valueOr(users, state.users),
        failures: { ...state.failures, users: failureOf(users) },
        usersError:
          users.status === "rejected"
            ? messageOf(users.reason, "Telegram users failed")
            : users.value.verdict === "block"
              ? (users.value.detail ?? "Telegram user discovery blocked")
              : null,
        usersLoading: false,
      }));
    },

    reset() {
      statusRun += 1;
      usersRun += 1;
      set(EMPTY);
    },
  };
});

// The passkey (PRF) unlock panel: whether this browser can offer it, whether it is on, and turning it on and off. Turning it
// on asks for the password and Secret Key, which are dropped as soon as the worker accepts them. The app owns the markup and
// every sentence.
import { createStore, type Observable } from "../observable.js";
import type { EnrollClient } from "./client.js";
import { enrollPrf } from "./prf.js";
import type { EnrollStatus } from "./protocol.js";
import { webauthnAvailable } from "./webauthn.js";

export interface PrfPanelFields {
  readonly password: string;
  readonly secretKey: string;
}

export interface PrfPanelState {
  /** This build can use a passkey at unlock and this browser has WebAuthn. Otherwise nothing is offered. */
  readonly available: boolean;
  readonly status: EnrollStatus | undefined;
  /** The form that asks for the password and Secret Key is open. */
  readonly asking: boolean;
  readonly fields: PrfPanelFields;
  readonly ready: boolean;
  readonly busy: boolean;
  readonly error: string;
}

export interface PrfPanelOptions {
  readonly client: Pick<EnrollClient, "call">;
  /** The app's unlock has the passkey handler. While false, passkey unlock is never offered. */
  readonly wired: boolean;
  readonly describe: (error: unknown) => string;
  /** The wording for a browser or passkey that cannot do this. */
  readonly unsupportedMessage: string;
  readonly webauthn?: () => boolean;
  readonly enroll?: typeof enrollPrf;
}

export interface PrfPanel extends Observable<PrfPanelState> {
  /** Read the status. Returns the stop, which ends any passkey session in the worker. */
  readonly watch: () => () => void;
  readonly ask: () => void;
  readonly set: (name: keyof PrfPanelFields, value: string) => void;
  readonly enable: () => Promise<void>;
  readonly remove: () => Promise<void>;
}

const EMPTY: PrfPanelFields = { password: "", secretKey: "" };
const complete = (f: PrfPanelFields): boolean => f.password !== "" && f.secretKey.trim() !== "";

export function createPrfPanel(options: PrfPanelOptions): PrfPanel {
  const { client, enroll = enrollPrf } = options;
  const store = createStore<PrfPanelState>({
    available: options.wired && (options.webauthn ?? webauthnAvailable)(),
    status: undefined,
    asking: false,
    fields: EMPTY,
    ready: false,
    busy: false,
    error: "",
  });
  const fill = (fields: PrfPanelFields): void => store.set({ fields, ready: complete(fields) });
  const refresh = (): void => {
    client.call("status", {}).then((status) => store.set({ status }), () => undefined);
  };

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    watch() {
      refresh();
      return () => {
        fill(EMPTY);
        void client.call("prf_abort", {}).catch(() => undefined);
      };
    },
    ask() {
      if (store.getState().available) store.set({ asking: true });
    },
    set: (name, value) => fill({ ...store.getState().fields, [name]: value }),
    async enable() {
      const { available, ready, busy, fields } = store.getState();
      if (!available || !ready || busy) return;
      store.set({ error: "", busy: true });
      try {
        await enroll({ client, password: fields.password, secretKey: fields.secretKey, accepted: () => fill(EMPTY) });
        store.set({ asking: false });
        refresh();
      } catch (error) {
        const code = (error as { code?: unknown } | null | undefined)?.code;
        store.set({ error: code === "unsupported" ? options.unsupportedMessage : options.describe(error) });
      } finally {
        store.set({ busy: false });
      }
    },
    async remove() {
      if (store.getState().busy) return;
      store.set({ error: "", busy: true });
      try {
        store.set({ status: await client.call("prf_remove", {}) });
      } catch (error) {
        store.set({ error: options.describe(error) });
      } finally {
        store.set({ busy: false });
      }
    },
  };
}

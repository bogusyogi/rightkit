/**
 * The new device's side of a pairing, driven: joining an existing account before any vault exists here. It carries
 * public messages, the password and the Secret Key, and drops the last two as soon as the call returns. The engine holds
 * every key and does every check. No wording lives here.
 */
import { EngineError } from "./engine.js";
import type { PairingWords } from "./pairingController.js";
import { classifyPairingError, joinNext, joinPolls, parseBundle, parseMessage, wireText, type JoinEvent, type JoinStep } from "./pairing.js";
import { createStore, pageHost, useController, type PollHost } from "./requestQueue.js";
import type { SyncClient } from "./sync.js";
import { useRef } from "react";

/** How often the engine is asked for the approving device's next message while the sync server carries the join. */
export const JOIN_POLL_MS = 2_000;

export interface JoinOptions {
  sync: Pick<SyncClient, "configure" | "setToken" | "join">;
  words: PairingWords;
  copyText: (text: string) => Promise<unknown>;
  onJoined: () => void;
  pollMs?: number;
  host?: PollHost;
}

export interface JoinState {
  step: JoinStep;
  session: string;
  relayed: boolean;
  invitation: string;
  account: string;
  host: string;
  token: string;
  input: string;
  typed: string;
  out: string;
  code: string;
  password: string;
  secretKey: string;
  busy: boolean;
  notice: string;
  copied: boolean;
}

/** The fields a person types; each has its setter. */
export type JoinField = "invitation" | "account" | "host" | "token" | "input" | "typed" | "password" | "secretKey";

/** Without an invitation the person has to name the account. */
export const joinNeedsAccount = (invitation: string): boolean => invitation.trim() === "";

/** What starting over drops. The invitation, account and server stay typed. */
const START = { step: "start", session: "", relayed: false, input: "", typed: "", out: "", code: "", password: "", secretKey: "", token: "", notice: "", copied: false } as const;

export function createJoinController({ sync, words, copyText, onJoined, pollMs = JOIN_POLL_MS, host = pageHost }: JoinOptions) {
  const store = createStore<JoinState>({ ...START, invitation: "", account: "", host: "", busy: false });
  /** Bumped by every reset, so an answer that arrives for an abandoned join is dropped. */
  let epoch = 0;
  let running = false;
  let polling = "";
  let stopPoll = () => {};

  const set = (patch: Partial<JoinState>) => { store.set(patch); arm(); };
  const reset = () => { epoch += 1; set(START); };

  /** A refusal that ends the join sends the person back to the start with the reason. */
  const failure = (e: unknown) => {
    const message = e instanceof Error ? e.message : String(e);
    const { ends, reason } = classifyPairingError(e instanceof EngineError ? e.code : "", message);
    if (ends) reset();
    set({ notice: words.refusal(reason, e) });
  };

  const run = async (work: (current: () => boolean) => Promise<void>) => {
    const mine = epoch;
    const current = () => mine === epoch;
    set({ busy: true, notice: "" });
    try {
      await work(current);
    } catch (e) {
      if (current()) failure(e);
    } finally {
      set({ busy: false });
    }
  };

  /** Moves by the shared rule. An event that does not apply in this step changes nothing. */
  const advance = (event: JoinEvent) => {
    const { step, relayed } = store.get();
    const to = joinNext(step, relayed, event);
    if (to) set({ input: "", step: to });
  };

  // Through the sync server the engine does the sending: these steps only ask it whether the approving device's next
  // message has arrived.
  const poll = (session: string, polled: "offer" | "draft" | "bundle") => {
    let live = true;
    // One question at a time: one still on its way when the join moves on would be told it is no longer open.
    let asking = false;
    const arrived = (event: "offer" | "drafted" | "bundled") => {
      const to = joinNext(store.get().step, true, event);
      if (to) set({ notice: "", step: to });
    };
    const tick = async () => {
      if (asking || !live) return;
      asking = true;
      try {
        if (polled === "offer") {
          const r = await sync.join.offer(session);
          if (live && !r.pending && r.code) { set({ code: r.code }); arrived("offer"); }
        } else if (polled === "draft") {
          const r = await sync.join.countersign(session);
          if (live && !r.pending && r.countersignature) arrived("drafted");
        } else {
          const r = await sync.join.accept(session);
          if (live && !r.pending && r.accepted) arrived("bundled");
        }
      } catch (e) {
        if (live) failure(e);
      } finally {
        asking = false;
      }
    };
    const stopTimer = host.every(() => void tick(), pollMs);
    void tick();
    return () => { live = false; stopTimer(); };
  };

  /** Keeps one poll per waiting session and step, and none otherwise. */
  function arm() {
    const { session, step, relayed } = store.get();
    const polled = running && session ? joinPolls(step, relayed) : undefined;
    const key = polled ? `${session} ${polled}` : "";
    if (key === polling) return;
    stopPoll();
    polling = key;
    stopPoll = polled ? poll(session, polled) : () => {};
  }

  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => { running = true; arm(); },
    stop: () => { running = false; arm(); },
    reset,
    /** Whether the fields this step requires are filled. A step that requires none is always ready. */
    ready: (): boolean => {
      const { step, invitation, account, input, typed, password, secretKey } = store.get();
      if (step === "start") return !joinNeedsAccount(invitation) || account.trim() !== "";
      if (step === "request" || step === "draft" || step === "bundle") return input.trim() !== "";
      if (step === "code") return typed.trim() !== "";
      if (step === "password") return password.length > 0 && secretKey.trim() !== "";
      return true;
    },
    type: (field: JoinField, value: string) => set({ [field]: value }),
    begin: () => run(async (current) => {
      const { invitation, account, host: server, token } = store.get();
      const invited = invitation.trim();
      // The host and the token go to the engine's settings first: the relay and every later sync use them. The typed
      // token leaves state whether or not the engine accepted it.
      try {
        if (server.trim() !== "") await sync.configure(server.trim());
        if (token.trim() !== "") await sync.setToken(token.trim());
      } finally {
        set({ token: "" });
      }
      const r = await sync.join.begin(invited !== "" ? { invitation: invited } : { account: account.trim() });
      if (!current()) return;
      set({ session: r.session, relayed: r.relay, out: wireText(r.request), copied: false });
      advance("begun");
    }),
    offer: async () => {
      const message = parseMessage(store.get().input);
      if (!message) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        const r = await sync.join.offer(store.get().session, message);
        if (!current()) return;
        set({ code: r.code ?? "", out: wireText(r.reveal ?? {}), copied: false });
        advance("offer");
      });
    },
    confirm: () => run(async (current) => {
      await sync.join.confirm(store.get().session, store.get().typed);
      if (!current()) return;
      set({ typed: "" });
      advance("confirmed");
    }),
    draft: async () => {
      const message = parseMessage(store.get().input);
      if (!message) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        const r = await sync.join.countersign(store.get().session, message);
        if (!current()) return;
        set({ out: r.countersignature ?? "", copied: false });
        advance("drafted");
      });
    },
    signed: () => { set({ out: "" }); advance("signed"); },
    bundle: async () => {
      const parsed = parseBundle(store.get().input);
      if (!parsed) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        await sync.join.accept(store.get().session, parsed);
        if (current()) advance("bundled");
      });
    },
    open: () => run(async () => {
      const { session, password, secretKey } = store.get();
      // The password and Secret Key leave state on success and on refusal alike.
      const r = await sync.join.finish(session, password, secretKey.trim()).finally(() => set({ password: "", secretKey: "" }));
      // The engine has written the vault even if the person has since started over.
      if (r.joined) onJoined();
    }),
    copy: () => run(async () => { await copyText(store.get().out); set({ copied: true }); }),
  };
}

export type JoinController = ReturnType<typeof createJoinController>;

/** The join for one view. The options are read when the view mounts; `onJoined` is always the latest. */
export function useJoin(options: JoinOptions) {
  const joined = useRef(options.onJoined);
  joined.current = options.onJoined;
  return useController<JoinState, JoinController>(() => createJoinController({ ...options, onJoined: () => joined.current() }));
}

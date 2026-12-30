/**
 * The approving device's side of a pairing, driven: it holds the session and the public messages, asks the engine one
 * step at a time by the rules in `pairing.ts`, and polls while the sync server carries the messages. The engine holds
 * every key and does every check. No wording lives here: the app says what a refusal reads as.
 */
import { errorText, isLocked, EngineError } from "./engine.js";
import { classifyPairingError, pairNext, pairPolls, parseMessage, wireText, type PairEvent, type PairingReason, type PairStep } from "./pairing.js";
import type { ViewGuard } from "./records.js";
import { createStore, pageHost, useController, type PollHost } from "./requestQueue.js";
import type { SyncClient } from "./sync.js";

/** How often the engine is asked for the new device's next message while the relay carries the pairing. */
export const PAIR_POLL_MS = 2_000;

export interface PairingWords {
  /** Shown when a pasted message is not one. */
  notJson: string;
  /** The words for a refusal. */
  refusal: (reason: PairingReason, error: unknown) => string;
}

/** `refusal` over the app's words by reason: a reason with none shows the engine's message, and an empty one `failed`. */
export const pairingRefusal = (words: Partial<Record<PairingReason, string>>, failed: string): PairingWords["refusal"] =>
  (reason, error) => words[reason] ?? (errorText(error) || failed);

export interface PairingOptions {
  sync: Pick<SyncClient, "pairInvite" | "pairBegin" | "pairReveal" | "pairCode" | "pairFinish" | "pairPoll">;
  guard: ViewGuard;
  words: PairingWords;
  copyText: (text: string) => Promise<unknown>;
  pollMs?: number;
  host?: PollHost;
}

export interface PairingState {
  step: "request" | "invite" | "waiting" | "offer" | "reveal" | "code" | "draft" | "bundle" | "done";
  session: string;
  relayed: boolean;
  input: string;
  typed: string;
  out: string;
  code: string;
  busy: boolean;
  notice: string;
  copied: boolean;
}

const START: Omit<PairingState, "busy"> = { step: "request", session: "", relayed: false, input: "", typed: "", out: "", code: "", notice: "", copied: false };

export function createPairingController({ sync, guard, words, copyText, pollMs = PAIR_POLL_MS, host = pageHost }: PairingOptions) {
  const store = createStore<PairingState>({ ...START, busy: false });
  /** Bumped by every reset, so an answer that arrives for an abandoned pairing is dropped. */
  let epoch = 0;
  let running = false;
  let polling = "";
  let stopPoll = () => {};

  const set = (patch: Partial<PairingState>) => { store.set(patch); arm(); };
  /** True while the call that may return the new device's bundle is out: starting over then would lose it. */
  let finishing = false;
  const reset = () => {
    if (finishing) return;
    epoch += 1;
    set(START);
  };

  /** A refusal that ends the session sends the person back to the start with the reason. */
  const failure = (e: unknown) => {
    const message = e instanceof Error ? e.message : String(e);
    const { ends, reason } = classifyPairingError(e instanceof EngineError ? e.code : "", message);
    if (ends) reset();
    set({ notice: words.refusal(reason, e) });
  };

  /** A `locked` refusal goes to the guard (back to the unlock screen); any other refusal is shown. */
  const run = async (work: (current: () => boolean) => Promise<void>) => {
    const mine = epoch;
    const current = () => mine === epoch;
    set({ busy: true, notice: "" });
    try {
      await guard(async () => {
        try {
          await work(current);
        } catch (e) {
          if (isLocked(e)) throw e;
          if (current()) failure(e);
        }
      }, (notice) => set({ notice }));
    } finally {
      set({ busy: false });
    }
  };

  /** Moves by the shared rule. An event that does not apply in this step changes nothing. */
  const advance = (event: PairEvent) => {
    const { step, relayed } = store.get();
    const to = pairNext(step, relayed, event);
    if (to) set({ input: "", step: to });
  };

  // Through the sync server the engine does the sending; this only asks it to move on and shows what it reports.
  const poll = (session: string, step: PairStep) => {
    let live = true;
    // One question at a time: one still on its way when the pairing finishes would be told it is no longer open.
    let asking = false;
    const tick = () => {
      if (asking || !live) return;
      asking = true;
      void guard(async () => {
        try {
          const r = await sync.pairPoll(session);
          if (!live) return;
          if (r.step === "code" && r.code) set({ code: r.code });
          const to = r.step === "code" && r.code ? pairNext(step, true, { type: "polled", to: "code" })
            : r.step === "done" ? pairNext(step, true, { type: "polled", to: "done" })
            : undefined;
          if (to) set({ notice: "", step: to });
        } catch (e) {
          if (isLocked(e)) throw e;
          if (live) failure(e);
        } finally {
          asking = false;
        }
      }, (notice) => set({ notice }));
    };
    const stopTimer = host.every(tick, pollMs);
    tick();
    return () => { live = false; stopTimer(); };
  };

  /** Keeps one poll per waiting session and step, and none otherwise. */
  function arm() {
    const { session, step, relayed } = store.get();
    const key = running && session && pairPolls(step, relayed) ? `${session} ${step}` : "";
    if (key === polling) return;
    stopPoll();
    polling = key;
    stopPoll = key ? poll(session, step) : () => {};
  }

  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => { running = true; arm(); },
    stop: () => { running = false; arm(); },
    reset,
    /** Whether the fields this step requires are filled. A step that requires none is always ready. */
    ready: (): boolean => {
      const { step, input, typed } = store.get();
      if (step === "request" || step === "reveal" || step === "draft") return input.trim() !== "";
      if (step === "code") return typed.trim() !== "";
      return true;
    },
    setInput: (input: string) => set({ input }),
    setTyped: (typed: string) => set({ typed }),
    invite: () => run(async (current) => {
      const r = await sync.pairInvite();
      if (!current()) return;
      set({ session: r.session, relayed: true, out: r.invitation, copied: false });
      advance({ type: "invited" });
    }),
    begin: async () => {
      const request = parseMessage(store.get().input);
      if (!request) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        const r = await sync.pairBegin(request);
        if (!current()) return;
        set({ session: r.session, out: wireText(r.offer) });
        advance({ type: "begun" });
      });
    },
    offerShown: () => { set({ copied: false }); advance({ type: "offer_shown" }); },
    reveal: async () => {
      const message = parseMessage(store.get().input);
      if (!message) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        const r = await sync.pairReveal(store.get().session, message);
        if (!current()) return;
        set({ code: r.code });
        advance({ type: "revealed" });
      });
    },
    check: () => run(async (current) => {
      const r = await sync.pairCode(store.get().session, store.get().typed);
      if (!current()) return;
      set({ typed: "", copied: false, ...(store.get().relayed ? {} : { out: wireText(r.draft) }) });
      advance({ type: "checked" });
    }),
    finish: () => run(async () => {
      finishing = true;
      try {
        const r = await sync.pairFinish(store.get().session, store.get().input.trim());
        set({ copied: false, out: r.bundle ? wireText(r.bundle) : "" });
        advance({ type: "finished", hasBundle: r.bundle !== undefined });
      } finally {
        finishing = false;
      }
    }),
    bundleDone: () => { set({ out: "" }); advance({ type: "bundle_done" }); },
    copy: () => guard(async () => { await copyText(store.get().out); set({ copied: true }); }),
  };
}

export type PairingController = ReturnType<typeof createPairingController>;

/** The approver's pairing for one view. The options are read when the view mounts. */
export const usePairing = (options: PairingOptions) => useController<PairingState, PairingController>(() => createPairingController(options));

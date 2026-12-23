// Settings read from and written to a host process: a polled snapshot, a send that routes protected keys through the host's
// owner check, and an owner-gated key upload. Commands, the owner check and the wording are the host's. Imports only `react`.
import { useCallback, useEffect, useRef, useState } from "react";

export interface HostSnapshotClient<S> {
  read(): Promise<S>;
  /** Runs `run` on the host's schedule and returns what stops it. */
  every(run: () => void, ms: number): () => void;
}

/** Polls the host's snapshot. A reply older than one already applied is dropped, and a good read clears only an error the poll raised. */
export function useHostSnapshot<S>(client: HostSnapshotClient<S>, pollMs: number) {
  const latest = useRef(client);
  latest.current = client;
  const [state, setState] = useState<S | null>(null);
  const [error, setErrorState] = useState<string | null>(null);
  const pollRaised = useRef(false);
  const setError = useCallback((next: string | null) => {
    pollRaised.current = false;
    setErrorState(next);
  }, []);
  const [settled, setSettled] = useState(false);
  const refresh = useRef<(() => void) | null>(null);
  const load = useCallback(() => refresh.current?.(), []);
  useEffect(() => {
    let live = true;
    let issued = 0;
    let applied = 0;
    async function read() {
      if (!live) return;
      const request = ++issued;
      let value: S | null = null;
      let failure: string | null = null;
      try {
        value = await latest.current.read();
      } catch (cause) {
        failure = String(cause);
      }
      if (!live || request < applied) return;
      applied = request;
      if (failure === null) {
        setState(value);
        if (pollRaised.current) setErrorState(null);
        pollRaised.current = false;
      } else {
        setErrorState(failure);
        pollRaised.current = true;
      }
      setSettled(true);
    }

    refresh.current = read;
    const stop = latest.current.every(read, pollMs);
    return () => {
      live = false;
      refresh.current = null;
      stop();
    };
  }, [pollMs]);
  return { state, error, setError, settled, load };
}

export type HostCommand = Record<string, unknown>;

export interface GuardedSendClient<R extends { status?: string }> {
  send(command: HostCommand): Promise<R>;
  /** True for a setting that needs the owner. Such a `set` never goes through `send`. */
  isProtected(key: string): boolean;
  /** Asks for the owner, then writes. */
  setProtected(key: string, value: unknown): Promise<unknown>;
  notSavedMessage(result: R): string;
}

export function createGuardedSend<R extends { status?: string }>(client: GuardedSendClient<R>, setError: (next: string | null) => void) {
  return (command: HostCommand): void => {
    setError(null);
    if (command.command === "set" && typeof command.key === "string" && client.isProtected(command.key)) {
      void client.setProtected(command.key, command.value).catch((e) => setError(String(e)));
      return;
    }
    void client
      .send(command)
      .then((result) => {
        const refused = result?.status === "rejected" || result?.status === "not_saved";
        const silent = command.command === "set" && result?.status === "pending";
        if (refused || silent) setError(client.notSavedMessage(result));
      })
      .catch((e) => setError(String(e)));
  };
}

export interface OwnerKeyFields {
  keyId: string;
  teamId: string;
  p8: string;
}

export interface OwnerKeyPlan {
  op: "set" | "clear";
  digest?: string;
}

export interface OwnerKeyClient<S, P> {
  status(): Promise<S>;
  /** What the owner signs for these fields. */
  digest(fields: OwnerKeyFields): Promise<string>;
  /** The platform's own owner check, or null where it has none and a PIN is the only way. Resolving null asks for the PIN. */
  prove: ((plan: OwnerKeyPlan) => Promise<P | null>) | null;
  set(fields: OwnerKeyFields, digest: string, proof: P | { pin: string } | Record<string, never>): Promise<unknown>;
  clear(proof: P | { pin: string } | Record<string, never>): Promise<unknown>;
  /** The owner-check message inside a failure, or null for any other failure. */
  ownerProblem(failure: unknown): string | null;
}

const say = (e: unknown): string => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));

/** A signing key the host stores only after the owner agrees. `asking` is set while a PIN is needed. */
export function useOwnerKey<S, P>(client: OwnerKeyClient<S, P>) {
  const latest = useRef(client);
  latest.current = client;
  const [status, setStatus] = useState<S | null>(null);
  const [keyId, setKeyId] = useState("");
  const [teamId, setTeamId] = useState("");
  const [p8, setP8] = useState("");
  const [fileName, setFileName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [asking, setAsking] = useState<OwnerKeyPlan | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  const load = async () => {
    try {
      setStatus(await latest.current.status());
    } catch {
      setStatus(null);
    }
  };
  useEffect(() => { void load(); }, []);

  const run = async (plan: OwnerKeyPlan, pin?: string) => {
    const host = latest.current;
    setBusy(true);
    setError(null);
    setProblem(null);
    try {
      const proof = pin || !host.prove ? null : await host.prove(plan);
      if (!pin && host.prove && !proof) {
        setAsking(plan);
        return;
      }
      const owner: P | { pin: string } | Record<string, never> = pin ? { pin } : proof ? proof : {};
      if (plan.op === "set") {
        await host.set({ keyId, teamId, p8 }, plan.digest ?? "", owner);
        setKeyId(""); setTeamId(""); setP8(""); setFileName("");
      } else {
        await host.clear(owner);
      }
      setAsking(null);
      await load();
    } catch (e) {
      const owned = host.ownerProblem(e);
      if (owned) {
        setAsking(plan);
        setProblem(owned);
      } else {
        setAsking(null);
        setError(say(e));
      }
    } finally {
      setBusy(false);
    }
  };

  return {
    status,
    keyId,
    setKeyId,
    teamId,
    setTeamId,
    p8,
    setP8,
    fileName,
    setFileName,
    busy,
    error,
    asking,
    problem,
    ready: keyId.trim() !== "" && teamId.trim() !== "" && p8.trim() !== "",
    save: async () => run({ op: "set", digest: await latest.current.digest({ keyId, teamId, p8 }) }),
    remove: () => void run({ op: "clear" }),
    submitPin: (pin: string) => { if (asking) void run(asking, pin); },
    cancel: () => { setAsking(null); setProblem(null); },
  };
}

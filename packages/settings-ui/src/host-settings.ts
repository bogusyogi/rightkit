// Settings read from and written to a host process: a polled snapshot, a send that routes protected keys through the host's
// owner check, and an owner-gated key upload. Commands, the owner check and the wording are the host's. Imports only `react`.
import { useCallback, useEffect, useRef, useState } from "react";
import type { Account } from "./account-logins-logic.js";
import { codedError } from "./errors.js";
import { OWNER_CHECK_CODES, quietSign, signOwnerChallenge, type OwnerSign, type OwnerSignature } from "./owner-pin-logic.js";
import type { Permission } from "./permissions-logic.js";
import type { ProtectedAsk } from "./pin-rows-logic.js";
import type { HelperRegistration } from "./service-rows-logic.js";
import type { ServiceUpdateState } from "./service-updates-logic.js";
import type { AppReference, WindowManagementState } from "./window-shortcuts-logic.js";

/** The desktop habits a macOS host runs, with what each still needs. */
export interface HostConveniences {
  accessibility: boolean;
  inputMonitoring: boolean;
  wanted: boolean;
  fnStatus: "off" | "running" | "needsAccessibility" | "needsInputMonitoring" | "failed";
  fnDetail: string;
  active: boolean;
  runningApps: AppReference[];
  autoQuitApps: AppReference[];
  cutPasteResults: { name: string; ok: boolean; detail: string }[];
  windowManagement?: WindowManagementState;
  settingsHotkey?: { shortcut: string; display: string; error: string };
}

/** One switch of a host's snapshot: whether the host has published it, and whether it is on. */
export const publishedSwitch = (settings: object | undefined | null, key: string): { published: boolean; on: boolean } => ({
  published: !!settings && key in settings,
  on: (settings as Record<string, unknown> | undefined | null)?.[key] === true,
});

/** A text setting of a host's snapshot, else null. */
export const publishedText = (settings: object | undefined | null, key: string): string | null => {
  const value = (settings as Record<string, unknown> | undefined | null)?.[key];
  return typeof value === "string" ? value : null;
};

/** A habit that reads the keyboard is on and accessibility is granted, but input monitoring is still missing. */
export const needsInputMonitoring = (on: unknown, host: Pick<HostConveniences, "accessibility" | "inputMonitoring">): boolean =>
  Boolean(on) && host.accessibility && !host.inputMonitoring;

/** The snapshot a desktop host publishes for its settings pages. */
export interface DesktopHostState {
  platform?: string;
  permissions: Permission[];
  permissionErrors: Record<string, string>;
  conveniences?: HostConveniences;
  version: string;
  settings: Record<string, string | number | boolean>;
  options: Record<string, string[]>;
  displays: { id: string; name: string }[];
  accounts: Account[];
  gauges: GaugeRow[];
  providerOrder: string[];
  launcherStatus: string | null;
  launcherStatusProblem?: boolean;
  clipboardStatus: string | null;
  screenshotStatus?: string | null;
  clipboardCount: number;
  clipboardBytes: number;
  windowManagement?: WindowManagementState;
  autoQuit?: { autoQuitApps: AppReference[]; runningApps: AppReference[] };
  settingsHotkey?: { shortcut: string; display: string; error: string };
  helper?: HelperRegistration;
  helperError?: string | null;
  membrane?: string;
  hubProcess: string;
  engineService: string;
  updates: ServiceUpdateState;
}

export interface GaugeRow {
  id: string;
  name: string;
  glyph: string;
  connected: boolean;
  order: number;
}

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

const refused = (status?: string): boolean => status === "rejected" || status === "not_saved";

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
        const silent = command.command === "set" && result?.status === "pending";
        if (refused(result?.status) || silent) setError(client.notSavedMessage(result));
      })
      .catch((e) => setError(String(e)));
  };
}

/** Which owner checks the owner allows: the platform's and the PIN, the platform's only, or the PIN only. */
export type OwnerCheckMode = "both" | "hello" | "pin";

export interface SettingAnswer {
  status?: string;
  reason?: string;
}

/** Why a setting was not saved: no answer yet, or the host's own reason. */
export const notSavedText = (answer: SettingAnswer | null | undefined, words: { noAnswer: string; notSaved: (why: string | undefined) => string }): string =>
  !answer || answer.status === "pending" ? words.noAnswer : words.notSaved(answer.reason ?? answer.status);

export interface ProtectedSettingsHost {
  isProtected(key: string): boolean;
  /** The setting's name as the platform's check shows it. */
  label(key: string): string;
  /** The platform's check that signs a challenge; null where the host checks the owner while it writes. */
  signer(): OwnerSign | null;
  challenge(key: string, value: unknown): Promise<{ needed?: boolean; kind?: string; challenge?: string; action?: string; client?: string }>;
  write(key: string, value: unknown, pin: string | null): Promise<unknown>;
  writeSigned(key: string, value: unknown, proof: OwnerSignature): Promise<unknown>;
  /** Writes a setting that needs no owner. */
  send(key: string, value: unknown): Promise<SettingAnswer | null>;
  ownerKeys(): Promise<{ ownerCheck?: { enrolled?: boolean } }>;
}

export interface ProtectedSettingsWords {
  signCancelled: string;
  signUnavailable: string;
  signNotAccepted: string;
  /** The platform's check failed and a PIN is not allowed. */
  platformOnly: string;
  notSavedMessage(answer: SettingAnswer): string;
}

/** Writes owner-only settings: the platform's check first, then a PIN where one is allowed. One per window. */
export function createProtectedSettings(host: ProtectedSettingsHost) {
  let mode: OwnerCheckMode = "both";
  let listener: ((ask: ProtectedAsk | null) => void) | null = null;

  /** False only when the platform's check alone is allowed and a key for it is enrolled. */
  const pinOffered = async (): Promise<boolean> => {
    if (mode !== "hello") return true;
    try {
      return (await host.ownerKeys()).ownerCheck?.enrolled !== true;
    } catch {
      return true;
    }
  };

  /** Null once the setting is written, else why the PIN is needed. Without a challenge the host decides on the plain write. */
  const writeWithCheck = async (sign: OwnerSign, words: ProtectedSettingsWords, key: string, value: unknown): Promise<string | null> => {
    const issued = await host.challenge(key, value).catch(() => null);
    if (issued === null || issued.needed === false) {
      await host.write(key, value, null);
      return null;
    }
    const { kind, challenge, client, action } = issued;
    if (kind !== "settings" || !challenge || !action || !client) return words.signUnavailable;
    const { proof, answer } = await signOwnerChallenge(quietSign(sign), {
      op: "settings", kind, challenge, client, action, key, label: host.label(key), value,
    });
    if (!proof) return answer.reason === "cancelled" ? words.signCancelled : words.signUnavailable;
    try {
      await host.writeSigned(key, value, proof);
      return null;
    } catch (e) {
      if (codedError(e, ["unlock_needs_auth", "pin_not_set"])) return words.signNotAccepted;
      throw e;
    }
  };

  /** Resolves when the setting is written or a PIN was asked for through `onAsk`. */
  const set = async (words: ProtectedSettingsWords, key: string, value: unknown, pin?: string): Promise<void> => {
    if (!pin && mode === "pin" && listener) {
      listener({ key, value, problem: null });
      return;
    }
    const sign = pin ? null : host.signer();
    if (sign) {
      const problem = await writeWithCheck(sign, words, key, value);
      if (problem !== null && !(await pinOffered())) throw new Error(words.platformOnly);
      if (problem !== null && !listener) throw new Error(problem);
      listener?.(problem === null ? null : { key, value, problem });
      return;
    }
    try {
      await host.write(key, value, pin || null);
      listener?.(null);
    } catch (e) {
      const coded = codedError(e, OWNER_CHECK_CODES);
      if (!coded || !listener) throw e;
      if (!pin && !(await pinOffered())) throw new Error(words.platformOnly);
      listener({ key, value, problem: pin || coded.code !== "unlock_needs_auth" ? coded.message : null });
    }
  };

  return {
    mode: (): OwnerCheckMode => mode,
    /** Takes the stored choice; anything unknown allows both. */
    setMode: (value: unknown): void => {
      mode = value === "hello" || value === "pin" ? value : "both";
    },
    pinOffered,
    /** What an approval card asks before it offers the platform's check or the PIN field. */
    needsOwner: { pinOnly: (): boolean => mode === "pin", pinOffered },
    /** Hears each PIN that is needed, and null once it no longer is. Returns the stop. */
    onAsk: (show: (ask: ProtectedAsk | null) => void): (() => void) => {
      listener = show;
      return () => {
        listener = null;
      };
    },
    set,
    /** Writes any setting: an owner-only one through `set`, another one through `send`, failing when it was not saved. */
    write: async (words: ProtectedSettingsWords, key: string, value: unknown): Promise<unknown> => {
      if (host.isProtected(key)) return set(words, key, value);
      const answer = await host.send(key, value);
      if (answer && (refused(answer.status) || answer.status === "pending")) throw new Error(words.notSavedMessage(answer));
      return answer;
    },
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

/** SHA-256 in hex over the domain and the fields, a line each: what the owner signs for a new key. */
export async function ownerKeyDigest(domain: string, { keyId, teamId, p8 }: OwnerKeyFields): Promise<string> {
  const bytes = new TextEncoder().encode(`${domain}\n${keyId}\n${teamId}\n${p8.trim()}`);
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(hash, (b) => b.toString(16).padStart(2, "0")).join("");
}

/** `OwnerKeyClient.prove` over a host challenge and the platform's owner check. `ops` names the two operations. */
export const ownerKeyProof =
  (host: { ops: Record<OwnerKeyPlan["op"], string>; issue(request: { op: string; digest: string | null }): Promise<{ challenge: string; client: string }>; sign: OwnerSign }) =>
  async (plan: OwnerKeyPlan): Promise<OwnerSignature | null> => {
    const kind = host.ops[plan.op];
    const { challenge, client } = await host.issue({ op: kind, digest: plan.digest ?? null });
    return (await signOwnerChallenge(host.sign, { op: plan.op === "set" ? `${kind}:${plan.digest}` : kind, challenge, client })).proof;
  };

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

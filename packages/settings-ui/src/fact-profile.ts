// A profile of facts about the person: questions the host asks, suggestions that wait for the owner's yes, and what is held.
// A suggestion is committed only after the host reports the owner approved it, and the host checks the request again on commit.
// Commands, the schedule and the wording are the host's.
import { useCallback, useEffect, useRef, useState } from "react";
import { errText } from "./errors.js";

export interface FactQuestion {
  area: string;
  key: string;
}

export interface FactProfileStatus {
  enabled: boolean;
  switches: { health: boolean; money: boolean };
  entries?: number;
  stale?: number;
  proposals?: number;
}

export interface FactEntry {
  id: string;
  area: string;
  key: string;
  value: string;
  source: string;
  sourceRef: string;
  trueFrom: string | null;
  state: "confirmed" | "proposed" | "stale";
  sensitivity: string;
  reviewBy: string | null;
  history: { value: string }[];
}

export interface FactProposal extends FactEntry {
  proposalId: string;
}

export interface FactList {
  entries: FactEntry[];
  proposals: FactProposal[];
  switches: { health: boolean; money: boolean };
}

export interface FactPrompt extends FactQuestion {
  prompt: string | null;
  reason: "unanswered" | "stale";
  current: string | null;
  proposals: { proposalId: string; value: string; source: string }[];
}

export interface FactFiling {
  request: string;
  summary: string;
}

export interface FactProfileClient<S extends { enabled: boolean }, L, Q extends FactQuestion> {
  status(): Promise<S>;
  list(): Promise<L>;
  questions(): Promise<Q[]>;
  answer(area: string, key: string, value: string): Promise<unknown>;
  reject(proposalId: string): Promise<unknown>;
  /** Files the request the owner approves. */
  requestConfirm(proposalId: string): Promise<FactFiling>;
  /** The owner's answer so far: "pending", "approved", or a closed state. */
  outcome(request: string): Promise<{ state?: string }>;
  commit(proposalId: string, request: string): Promise<unknown>;
  /** Runs `run` on the host's schedule and returns what stops it. */
  every(run: () => void): () => void;
}

export interface FactProfileMessages {
  denied: string;
  expired: string;
}

export const factId = (question: FactQuestion): string => `${question.area}/${question.key}`;

/** The facts held, by area, in the order the areas first appear. */
export function factsByArea(entries: readonly FactEntry[]): [string, FactEntry[]][] {
  const areas = new Map<string, FactEntry[]>();
  for (const entry of entries) areas.set(entry.area, [...(areas.get(entry.area) ?? []), entry]);
  return [...areas];
}

/** The name of an area the host has no word for. */
export const areaName = (slug: string): string => slug.charAt(0).toUpperCase() + slug.slice(1);

/** Asks for the answer to every waiting request. A failed read is asked again on the next run. */
export function checkFilings(
  filings: Record<string, FactFiling>,
  outcome: (request: string) => Promise<{ state?: string }>,
  approved: (proposalId: string, request: string) => void,
  closed: (proposalId: string, state: string) => void,
): void {
  for (const [proposalId, filing] of Object.entries(filings)) {
    outcome(filing.request)
      .then((reply) => {
        if (reply.state === "approved") approved(proposalId, filing.request);
        else if (reply.state && reply.state !== "pending") closed(proposalId, reply.state);
      })
      .catch(() => {});
  }
}

const without = <T,>(map: Record<string, T>, key: string): Record<string, T> => {
  const { [key]: _gone, ...rest } = map;
  return rest;
};

export function useFactProfile<S extends { enabled: boolean }, L, Q extends FactQuestion>(
  client: FactProfileClient<S, L, Q>,
  messages: FactProfileMessages,
) {
  const latest = useRef({ client, messages });
  latest.current = { client, messages };
  const [status, setStatus] = useState<S | null>(null);
  const [list, setList] = useState<L | null>(null);
  const [questions, setQuestions] = useState<Q[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [filings, setFilings] = useState<Record<string, FactFiling>>({});
  const filingsRef = useRef(filings);
  filingsRef.current = filings;

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const next = await latest.current.client.status();
      setStatus(next);
      if (next.enabled) {
        setList(await latest.current.client.list());
        setQuestions(await latest.current.client.questions());
      } else {
        setList(null);
        setQuestions([]);
      }
      setError(null);
    } catch (reason) {
      setError(errText(reason));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const answer = useCallback(
    async (question: Q) => {
      const id = factId(question);
      const value = (drafts[id] ?? "").trim();
      if (value === "") return;
      setBusy(id);
      try {
        await latest.current.client.answer(question.area, question.key, value);
        setDrafts((d) => ({ ...d, [id]: "" }));
        await load();
      } catch (reason) {
        setError(errText(reason));
      } finally {
        setBusy(null);
      }
    },
    [drafts, load],
  );

  /** An answer can be saved: something is typed and it is not already on its way. */
  const canAnswer = (question: Q): boolean => {
    const id = factId(question);
    return busy !== id && (drafts[id] ?? "").trim() !== "";
  };

  const reject = useCallback(
    async (proposalId: string) => {
      setBusy(proposalId);
      try {
        await latest.current.client.reject(proposalId);
        await load();
      } catch (reason) {
        setError(errText(reason));
      } finally {
        setBusy(null);
      }
    },
    [load],
  );

  const requestConfirm = useCallback(async (proposalId: string) => {
    setBusy(proposalId);
    try {
      const filed = await latest.current.client.requestConfirm(proposalId);
      setFilings((f) => ({ ...f, [proposalId]: filed }));
      setError(null);
    } catch (reason) {
      setError(errText(reason));
    } finally {
      setBusy(null);
    }
  }, []);

  const finish = useCallback(
    async (proposalId: string, request: string) => {
      try {
        await latest.current.client.commit(proposalId, request);
        setFilings((f) => without(f, proposalId));
        await load();
      } catch (reason) {
        setError(errText(reason));
      }
    },
    [load],
  );

  useEffect(() => {
    if (Object.keys(filings).length === 0) return;
    return latest.current.client.every(() =>
      checkFilings(
        filingsRef.current,
        (request) => latest.current.client.outcome(request),
        (proposalId, request) => void finish(proposalId, request),
        (proposalId, state) => {
          setFilings((f) => without(f, proposalId));
          setError(state === "denied" ? latest.current.messages.denied : latest.current.messages.expired);
        },
      ),
    );
  }, [filings, finish]);

  return { status, list, questions, error, loading, load, drafts, setDrafts, busy, filings, answer, canAnswer, reject, requestConfirm };
}

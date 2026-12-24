import { useState } from "react";

type JudgedComparison = { mapping: { label: string; model: string }[]; winnerLabel?: string | null };

export interface UseBlindCompareOptions<Config, Entry, Judged extends JudgedComparison> {
  config: Config | null;
  models: { id: string; enabled: boolean; displayName?: string | null; modelSlug?: string | null }[];
  runCompare: (config: Config, prompt: string, models: string[]) => Promise<{ id: string; entries: Entry[] }>;
  judgeCompare: (config: Config, id: string, label: string) => Promise<Judged>;
  /** Shown when a failure carries no message of its own. */
  runFailedMessage: string;
  judgeFailedMessage: string;
}

/** A blind model comparison: pick models, run one prompt, judge a label, reveal. */
export function useBlindCompare<Config, Entry, Judged extends JudgedComparison>({
  config,
  models,
  runCompare,
  judgeCompare,
  runFailedMessage,
  judgeFailedMessage,
}: UseBlindCompareOptions<Config, Entry, Judged>) {
  const [prompt, setPrompt] = useState("");
  const [selected, setSelected] = useState<string[]>([]);
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<{ id: string; entries: Entry[] } | null>(null);
  const [reveal, setReveal] = useState<Judged | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [picking, setPicking] = useState<string | null>(null);

  const enabledModels = models.filter((m) => m.enabled);

  const modelForLabel = (label: string) =>
    reveal?.mapping.find((m) => m.label === label)?.model ?? null;

  const isWinner = (label: string) => reveal?.winnerLabel === label;

  function toggle(id: string) {
    setSelected((s) => (s.includes(id) ? s.filter((m) => m !== id) : [...s, id]));
  }

  const ready = Boolean(config) && Boolean(prompt.trim()) && selected.length >= 2;
  /** A comparison needs a connection, a prompt, two models and no run in flight. */
  const canRun = ready && !running;

  async function run() {
    if (!config || !ready) return;
    setRunning(true);
    setError(null);
    setResult(null);
    setReveal(null);
    try {
      const r = await runCompare(config, prompt.trim(), selected);
      setResult({ id: r.id, entries: r.entries });
    } catch (e) {
      setError(e instanceof Error ? e.message : runFailedMessage);
    } finally {
      setRunning(false);
    }
  }

  async function pick(label: string) {
    if (!config || !result || picking) return;
    setPicking(label);
    setError(null);
    try {
      setReveal(await judgeCompare(config, result.id, label));
    } catch (e) {
      setError(e instanceof Error ? e.message : judgeFailedMessage);
    } finally {
      setPicking(null);
    }
  }

  const slug = (id: string) => {
    const m = models.find((x) => x.id === id);
    return m?.displayName || m?.modelSlug || id;
  };

  return {
    prompt,
    setPrompt,
    selected,
    toggle,
    running,
    result,
    reveal,
    error,
    picking,
    enabledModels,
    modelForLabel,
    isWinner,
    run,
    canRun,
    pick,
    slug,
  };
}

import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import type { UserQuestion } from "@rightkit/agent-ui-core/lib/types";
import type { QuestionAnswers } from "@rightkit/agent-ui-core/lib/questionAnswers";

/**
 * State behind a question prompt: selections that reset when the questions change, answers keyed by
 * question position, and Escape to decline.
 */
export function useQuestionSelections(
  questions: UserQuestion[],
  onSubmit: (answers: QuestionAnswers) => void,
  onDecline: () => void,
) {
  const [selections, setSelections] = useState<Record<string, string[]>>({});
  const questionSignature = useMemo(
    () =>
      questions
        .map((question, index) =>
          [
            index,
            question.header,
            question.question,
            question.multiSelect,
            question.options.map((option) => `${option.label}\u0000${option.description}`).join("\u0001"),
          ].join("\u0002"),
        )
        .join("\u0003"),
    [questions],
  );

  useEffect(() => {
    void questionSignature;
    setSelections({});
  }, [questionSignature]);

  const keyedQuestions = useMemo(() => {
    const seen = new Map<string, number>();
    return questions.map((question, position) => {
      const base = `${question.header}\u0000${question.question}`;
      const occurrence = seen.get(base) ?? 0;
      seen.set(base, occurrence + 1);
      return { id: `${base}\u0000${occurrence}`, index: position, question };
    });
  }, [questions]);

  const onDeclineRef = useRef(onDecline);
  onDeclineRef.current = onDecline;
  useEffect(() => {
    if (questions.length === 0) return;
    function onKey(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      event.preventDefault();
      onDeclineRef.current();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [questions.length]);

  const picked = (index: number): string[] => selections[String(index)] ?? [];

  function toggle(index: number, label: string, multi: boolean) {
    const key = String(index);
    setSelections((previous) => {
      const current = previous[key] ?? [];
      if (!multi) return { ...previous, [key]: [label] };
      return current.includes(label)
        ? { ...previous, [key]: current.filter((value) => value !== label) }
        : { ...previous, [key]: [...current, label] };
    });
  }

  const allAnswered = questions.every((_, index) => picked(index).length > 0);

  function submit(event?: FormEvent<HTMLFormElement>) {
    event?.preventDefault();
    if (!allAnswered) return;
    const answers: Record<string, string | string[]> = {};
    questions.forEach((question, index) => {
      const selection = picked(index);
      answers[String(index)] = question.multiSelect ? selection : (selection[0] ?? "");
    });
    onSubmit(answers);
  }

  return { keyedQuestions, picked, toggle, allAnswered, submit } as const;
}

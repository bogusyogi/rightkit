import { useEffect, useMemo, useState, type RefObject } from "react";
import type { UserQuestion, UserQuestionOption } from "@rightkit/agent-ui-core/lib/types";

export type StructuredQuestionOption = UserQuestionOption & { preview?: string };
export type StructuredQuestion = Omit<UserQuestion, "options"> & {
  options: StructuredQuestionOption[];
};

export interface StructuredQuestionAnswerState {
  selected: string[];
  otherText: string;
}

export function questionKey(index: number): string {
  return String(index);
}

export function buildStructuredQuestionAnswers(
  questions: StructuredQuestion[],
  state: StructuredQuestionAnswerState[],
  otherLabel: string,
): Record<string, string | string[]> {
  const answers: Record<string, string | string[]> = {};
  questions.forEach((question, index) => {
    const current = state[index] ?? { selected: [], otherText: "" };
    const custom = current.otherText.trim();
    const values = current.selected.map((value) =>
      value === otherLabel && custom ? custom : value,
    );
    answers[questionKey(index)] = question.multiSelect
      ? values
      : (values[0] ?? "");
  });
  return answers;
}

/** Every question needs a choice, and the free-text choice needs its text. */
export function structuredAnswersIncomplete(
  questions: StructuredQuestion[],
  state: StructuredQuestionAnswerState[],
  otherLabel: string,
): boolean {
  return questions.some((_, index) => {
    const current = state[index];
    if (!current || current.selected.length === 0) return true;
    return current.selected.includes(otherLabel) && current.otherText.trim() === "";
  });
}

/** Hands the answers over only when they are complete, however the submit was asked for. */
export function submitStructuredAnswers(
  questions: StructuredQuestion[],
  state: StructuredQuestionAnswerState[],
  otherLabel: string,
  onSubmit: (answers: Record<string, string | string[]>) => void,
): void {
  if (structuredAnswersIncomplete(questions, state, otherLabel)) return;
  onSubmit(buildStructuredQuestionAnswers(questions, state, otherLabel));
}

/** Selection state for a set of structured questions; `otherLabel` is the free-text choice. */
export function useStructuredAnswers(questions: StructuredQuestion[], otherLabel: string) {
  const [state, setState] = useState<StructuredQuestionAnswerState[]>(() =>
    questions.map(() => ({ selected: [], otherText: "" })),
  );
  const focusedOptions = useMemo(
    () =>
      questions.map((question, index) => {
        const selected = state[index]?.selected[0];
        return selected
          ? question.options.find((option) => option.label === selected) ?? null
          : null;
      }),
    [questions, state],
  );

  const submitDisabled = useMemo(
    () => structuredAnswersIncomplete(questions, state, otherLabel),
    [otherLabel, questions, state],
  );

  function handleSelect(questionIndex: number, label: string, multi: boolean) {
    setState((previous) => {
      const next = [...previous];
      const current = next[questionIndex] ?? { selected: [], otherText: "" };
      next[questionIndex] = multi
        ? {
            ...current,
            selected: current.selected.includes(label)
              ? current.selected.filter((value) => value !== label)
              : [...current.selected, label],
          }
        : { ...current, selected: [label] };
      return next;
    });
  }

  function handleOtherText(questionIndex: number, value: string) {
    setState((previous) => {
      const next = [...previous];
      next[questionIndex] = {
        ...(next[questionIndex] ?? { selected: [], otherText: "" }),
        otherText: value,
      };
      return next;
    });
  }

  return {
    state,
    focusedOptions,
    submitDisabled,
    handleSelect,
    handleOtherText,
    submit: (onSubmit: (answers: Record<string, string | string[]>) => void) =>
      submitStructuredAnswers(questions, state, otherLabel, onSubmit),
  } as const;
}

/** Whether any option of the question carries a preview to show beside the choices. */
export function questionHasPreview(question: StructuredQuestion): boolean {
  return question.options.some((option) => Boolean(option.preview));
}

/** Moves focus to the element while `active` holds. */
export function useFocusWhileActive(ref: RefObject<HTMLElement | null>, active: boolean): void {
  useEffect(() => {
    if (active) ref.current?.focus();
  }, [active, ref]);
}

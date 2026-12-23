import { useEffect, useRef } from "react";

import { useEscapeOwner } from "@rightkit/react-shell/react";
import { getPlatform } from "@rightkit/platform-ui";
import { registerShortcut } from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";

export function actionModifierLabel(): string {
  const platform = getPlatform();
  return platform === "macos" || platform === "ios" ? "⌘" : "Ctrl+";
}

export function useQuestionCardKeys({
  questionCount,
  submitLabel,
  onSubmit,
  onCancel,
}: {
  questionCount: number;
  submitLabel: string;
  onSubmit: () => void;
  onCancel: () => void;
}) {
  const onCancelRef = useRef(onCancel);
  onCancelRef.current = onCancel;
  const onSubmitRef = useRef(onSubmit);
  onSubmitRef.current = onSubmit;
  const questionCountRef = useRef(questionCount);
  questionCountRef.current = questionCount;
  const submitLabelRef = useRef(submitLabel);

  useEffect(() => {
    if (questionCount === 0) onCancelRef.current();
  }, [questionCount]);

  useEscapeOwner(true, () => {
    onCancelRef.current();
  });

  useEffect(
    () =>
      registerShortcut({
        id: "question.submit",
        chord: "mod+enter",
        label: submitLabelRef.current,
        hidden: true,
        allowDefaultPrevented: true,
        run: () => {
          if (questionCountRef.current > 0) onSubmitRef.current();
          return true;
        },
      }),
    [],
  );
}

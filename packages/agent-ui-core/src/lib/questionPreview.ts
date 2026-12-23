/** True when any question offers options with a preview, which needs the structured question card. */
export function questionsHavePreview(
  questions: ReadonlyArray<{ options: ReadonlyArray<object> }>,
): boolean {
  return questions.some((question) => question.options.some((option) => "preview" in option));
}

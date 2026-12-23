export type QuestionAnswerValue = string | string[] | { __declined: true };

export type QuestionAnswers = Record<string, QuestionAnswerValue> | { __declined: true };

export const DECLINED_QUESTION_ANSWER: QuestionAnswers = { __declined: true };

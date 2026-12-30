// Card fill plan, made by the core only from the owner's explicit selection and only for a card form.
import type { CardRole } from "./forms.js";
import { core } from "./loader.js";
import { type FillInput, type PlanVerdict, boxed } from "./plan.js";

export interface CardSelection {
  id: string;
  holder: string;
  number: string;
  expiryMonth: string;
  expiryYear: string;
  cvc: string;
  // Only when true is the CVC written, and only into a field that is a CVC field.
  cvcSelected: boolean;
}

// The label the owner sees for each role. The app supplies the words.
export type CardLabels = Record<CardRole, string>;

export function planCardFill(input: FillInput, selection: CardSelection, labels: CardLabels): PlanVerdict {
  return boxed(input, core.plan_card(input, selection, labels));
}

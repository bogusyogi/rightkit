// Card fill plan, made only from the owner's explicit selection and only for a form that classifies as a card form. The
// plan is bound to tab, document, frame origin and form (FormBinding); a form whose submission target is another origin or
// not https is refused; no submit is ever planned; the CVC is planned only when the owner selected it.

import { type CardRole, classifyForm, cardRoleOf } from "./forms.js";
import { type FillInput, type FillPlan, type PlanVerdict, guardForm, plainText, MAX_SELECTION_ID_CHARS } from "./plan.js";
import { Secret } from "./secret.js";

// What the owner selected for this fill. The core does not store it; the app passes it in for one plan.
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

const MAX_HOLDER_CHARS = 256;

function refuse(reason: string): PlanVerdict {
  return { ok: false, reason };
}

// Validates and formats the selection's values. Returns null when any value the plan would need is malformed.
function cardValues(selection: CardSelection): Map<CardRole, string> | null {
  const number = selection.number.replace(/[ -]/g, "");
  if (!/^\d{12,19}$/.test(number)) return null;
  const month = selection.expiryMonth.trim();
  const year = selection.expiryYear.trim();
  if (!/^(0?[1-9]|1[0-2])$/.test(month)) return null;
  if (!/^(\d{2}|\d{4})$/.test(year)) return null;
  if (!plainText(selection.holder, MAX_HOLDER_CHARS)) return null;
  const paddedMonth = month.padStart(2, "0");
  const values = new Map<CardRole, string>([
    ["number", number],
    ["expiry-month", paddedMonth],
    ["expiry-year", year],
    // The combined field is always MM/YY, whatever the owner's year length; the separate year field keeps the owner's value.
    ["expiry", `${paddedMonth}/${year.slice(-2)}`],
    ["holder", selection.holder],
  ]);
  if (selection.cvcSelected) {
    if (!/^\d{3,4}$/.test(selection.cvc)) return null;
    values.set("cvc", selection.cvc);
  }
  return values;
}

// Plans a card fill. Refused when the form is not a card form, when the selection is malformed, when the form's place is
// not usable (see guardForm), or when nothing on the form would receive a value. A refused plan has no steps at all.
export function planCardFill(input: FillInput, selection: CardSelection, labels: CardLabels): PlanVerdict {
  if (!plainText(selection.id, MAX_SELECTION_ID_CHARS) || selection.id === "") return refuse("bad_selection");
  const guard = guardForm(input);
  if (!guard.ok) return refuse(guard.reason);
  if (classifyForm(input.fields, input.viewport) !== "card") return refuse("not_card_form");
  const values = cardValues(selection);
  if (values === null) return refuse("bad_selection");

  const steps: FillPlan["steps"] = [];
  const preview: FillPlan["preview"] = [];
  for (const target of guard.targets) {
    const role = cardRoleOf(target);
    if (role === null) continue;
    if (role === "cvc" && !selection.cvcSelected) continue;
    const value = values.get(role);
    if (value === undefined || value === "") continue;
    steps.push({ fieldKey: target.key, role, label: labels[role], value: new Secret(value) });
    preview.push({ fieldKey: target.key, role, label: labels[role] });
  }
  if (steps.length === 0) return refuse("nothing_to_fill");
  return { ok: true, plan: { binding: input.binding, selectionId: selection.id, steps, preview } };
}

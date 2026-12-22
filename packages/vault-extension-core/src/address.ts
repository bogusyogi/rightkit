// Address and identity fill plan, made only from the owner's explicit profile selection. A field receives a value only when
// its autocomplete token maps to a profile role (addressRoleOf); a birthday, a title, a user name or a card field never
// does. Refused on login, sign-up and change-password forms, on a form whose submission target is another origin or not
// https, and on any value that is not plain text. No submit is ever planned.

import { type AddressRole, classifyForm, addressRoleOf } from "./forms.js";
import { type FillInput, type FillPlan, type PlanVerdict, guardForm, plainText, MAX_SELECTION_ID_CHARS } from "./plan.js";
import { Secret } from "./secret.js";

// The owner's chosen profile for one fill.
export interface AddressSelection {
  id: string;
  values: Record<AddressRole, string>;
}

// The label the owner sees for each role. The app supplies the words.
export type AddressLabels = Record<AddressRole, string>;

const MAX_VALUE_CHARS = 256;

const ROLES: readonly AddressRole[] = [
  "fullName",
  "givenName",
  "familyName",
  "organization",
  "line1",
  "line2",
  "city",
  "region",
  "postalCode",
  "country",
  "email",
  "phone",
];

function refuse(reason: string): PlanVerdict {
  return { ok: false, reason };
}

// Plans an address fill. A checkout form (card kind) may carry address fields; a login, sign-up or change-password form
// may not. Refused when no field maps to a role that has a value.
export function planAddressFill(input: FillInput, selection: AddressSelection, labels: AddressLabels): PlanVerdict {
  if (selection.id === "" || !plainText(selection.id, MAX_SELECTION_ID_CHARS)) return refuse("bad_selection");
  for (const role of ROLES) {
    const value = selection.values[role];
    if (typeof value !== "string" || !plainText(value, MAX_VALUE_CHARS)) return refuse("bad_selection");
  }
  const guard = guardForm(input);
  if (!guard.ok) return refuse(guard.reason);
  const kind = classifyForm(input.fields, input.viewport);
  if (kind !== "address" && kind !== "card") return refuse("not_address_form");

  const steps: FillPlan["steps"] = [];
  const preview: FillPlan["preview"] = [];
  for (const target of guard.targets) {
    const role = addressRoleOf(target);
    if (role === null) continue;
    const value = selection.values[role];
    if (value === "") continue;
    steps.push({ fieldKey: target.key, role, label: labels[role], value: new Secret(value) });
    preview.push({ fieldKey: target.key, role, label: labels[role] });
  }
  if (steps.length === 0) return refuse("nothing_to_fill");
  return { ok: true, plan: { binding: input.binding, selectionId: selection.id, steps, preview } };
}

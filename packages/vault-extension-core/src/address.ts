// Address and identity fill plan, made by the core only from the owner's explicit profile selection.
import type { AddressRole } from "./forms.js";
import { core } from "./loader.js";
import { type FillInput, type PlanVerdict, boxed } from "./plan.js";

// The owner's chosen profile for one fill.
export interface AddressSelection {
  id: string;
  values: Record<AddressRole, string>;
}

// The label the owner sees for each role. The app supplies the words.
export type AddressLabels = Record<AddressRole, string>;

export function planAddressFill(input: FillInput, selection: AddressSelection, labels: AddressLabels): PlanVerdict {
  return boxed(input, core.plan_address(input, selection, labels));
}

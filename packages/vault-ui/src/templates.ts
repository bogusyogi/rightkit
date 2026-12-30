/**
 * Record types, editing, checking and trashing an item (`vault.templates`, `vault.edit`, `vault.validate`, `vault.trash`).
 * The engine decides every rule: which fields a record type has, which are secret, which may be generated, which plain
 * fields only the engine writes, and whether an edit is valid. Nothing here keeps a secret or works out a rule.
 */
import type { EngineCall } from "./engine.js";
import type { ItemKind, ItemMeta, ItemSummary } from "./vault.js";

/** The commands this client sends. */
export type TemplateCommand =
  | "vault.edit"
  | "vault.form"
  | "vault.forms"
  | "vault.item_type.new"
  | "vault.templates"
  | "vault.trash"
  | "vault.validate";

export type FormInputKind =
  | "text" | "multiline" | "date" | "month" | "url" | "email" | "phone" | "number"
  | "country" | "reference" | "secret" | "card_number" | "card_expiry" | "pin" | "one_time_seed";

export type FormGenerateKind = "password" | "pin" | "username";

export interface FormFieldDescription {
  name: string;
  label?: string | null;
  input: FormInputKind;
  secret: boolean;
  required: boolean;
  generate?: FormGenerateKind;
}

export interface FormDescription {
  template: string;
  kind: ItemKind;
  username: boolean;
  websites: boolean;
  addresses: boolean;
  custom_fields: boolean;
  editable: boolean;
  fields: FormFieldDescription[];
}

/** How a field's value is written and shown (the engine's `FieldKind`, snake_case). */
export type TemplateFieldKind =
  | "text" | "secret" | "multiline" | "date" | "month" | "url" | "email" | "phone"
  | "otp" | "number" | "country" | "reference";

export interface TemplateField {
  name: string;
  kind: TemplateFieldKind;
  /** Secret fields go in the item's secrets, never in its plain fields. */
  secret: boolean;
  required: boolean;
  /** True only where a generated password makes sense for this secret. */
  generate: boolean;
}

export interface RecordTemplate {
  id: string;
  kind: ItemKind;
  fields: TemplateField[];
  /** Plain field names only the engine writes. The form never edits them and sends them back unchanged. */
  managed_fields: string[];
}

/**
 * Save an edit to an existing item. `expected_revision` makes the engine refuse a stale write. `set_secrets` holds only
 * values typed in this form; `remove_secrets` names stored secrets to drop. Stored secrets not named stay as they are,
 * so no stored secret is read or sent back. `meta` replaces the item's details as a whole, so send all of it.
 */
export interface ItemEditInput {
  collection: string;
  kind: ItemKind;
  title: string;
  username: string;
  origins: string[];
  fields: Record<string, string>;
  set_secrets: Record<string, string>;
  remove_secrets: string[];
  meta: ItemMeta;
}

/**
 * Check a record against its record type before it is saved: required fields are present and each value has its kind's
 * format. `stored` names the secrets the item already holds that this save keeps, so they count as present. The engine
 * decides; nothing is stored by this call.
 */
export interface ItemCheckInput {
  kind: ItemKind;
  meta: ItemMeta;
  fields: Record<string, string>;
  secrets: Record<string, string>;
  stored: string[];
}

/** The typed calls over an injected engine call. */
export function createTemplateClient(call: EngineCall<TemplateCommand>) {
  /** Every record type this engine knows, in the order an editor offers them. */
  const listTemplates = async (): Promise<RecordTemplate[]> =>
    (await call<{ templates: RecordTemplate[] }>("vault.templates")).templates;

  /** Every editor form description this engine knows (P5.1). */
  const listForms = async (): Promise<FormDescription[]> =>
    (await call<{ forms: FormDescription[] }>("vault.forms")).forms;

  /** The editor form description for an existing item (including custom types). */
  const getForm = (id: string): Promise<FormDescription> =>
    call<FormDescription>("vault.form", { id });

  /** Initial metadata and form for a new item created from a user-defined item type. */
  const newItemType = (id: string): Promise<{ meta: ItemMeta; form: FormDescription }> =>
    call<{ meta: ItemMeta; form: FormDescription }>("vault.item_type.new", { id });

  const editItem = (item: ItemSummary, edit: ItemEditInput) =>
    call<ItemSummary>("vault.edit", { id: item.id, expected_revision: item.revision, ...edit });

  const checkItem = async (input: ItemCheckInput): Promise<true> => {
    await call<unknown>("vault.validate", { ...input });
    return true;
  };

  /** Move an item to the trash. It can be restored until the trash is emptied. */
  const trashItem = (id: string) => call<{ trashed: boolean }>("vault.trash", { id });

  return { listTemplates, listForms, getForm, newItemType, editItem, checkItem, trashItem };
}
export type TemplateClient = ReturnType<typeof createTemplateClient>;

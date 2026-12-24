/**
 * Vault import, sealed export and plain-text export (`vault.import.*`, `vault.export.*`). Shapes follow
 * `rightkit-vault-engine/src/import.rs`. A preview returns the plan and the secret-free report; parsing and key
 * derivation run inside the engine.
 */
import type { EngineCall } from "./engine.js";

/** The commands this client sends. */
export type MigrationCommand =
  | "vault.export.open"
  | "vault.export.sealed"
  | "vault.import.commit"
  | "vault.import.preview";

/** The engine's name for its sealed export (`SourceFormat::RightPassExport`). It is read with a passphrase, never a key file. */
export const SEALED_EXPORT_FORMAT = "rightpass_export";

/** Every source format the engine reads from another manager (`SourceFormat::as_str`). The host names its own sealed format. */
export const IMPORT_FORMATS = [
  "nordpass_csv",
  "1password_csv",
  "1password_1pux",
  "bitwarden_csv",
  "bitwarden_json",
  "bitwarden_encrypted_json",
  "keepass_xml",
  "keepass_kdbx",
  "fido_cxf_json",
  "chrome_csv",
  "edge_csv",
  "brave_csv",
  "opera_csv",
  "firefox_csv",
  "apple_csv",
  "lastpass_csv",
  "dashlane_csv",
  "keeper_csv",
  "roboform_csv",
  "proton_pass_json",
] as const;
export type ImportFormat = (typeof IMPORT_FORMATS)[number];

/** Formats that take a password (`import_with_password`). Other formats refuse one, so the window sends none. */
export const PASSWORD_FORMATS: readonly string[] = ["keepass_kdbx", "bitwarden_encrypted_json"];
/** Formats that take a key file. Only KeePass databases do. */
export const KEY_FILE_FORMATS: readonly string[] = ["keepass_kdbx"];

/** `folders`: what becomes of a source folder. `duplicates`: what happens to an account the vault already holds with other content. */
export type FolderMode = "tags" | "folder" | "collections" | "ignore";
export type DuplicateMode = "skip" | "keep_both";
export type PlaintextKind = "csv" | "cxf";

/** The choices of each, in the order to offer them. */
export const FOLDER_MODES: readonly FolderMode[] = ["tags", "folder", "collections", "ignore"];
export const DUPLICATE_MODES: readonly DuplicateMode[] = ["skip", "keep_both"];
export const PLAINTEXT_KINDS: readonly PlaintextKind[] = ["csv", "cxf"];

export interface SourceRef {
  record: string;
  title: string;
}

/** What a source record is called: its title, or the source's own name for it when it has none. */
export const sourceLabel = (ref: SourceRef): string => ref.title || ref.record;

export interface TypeCount {
  rows: number;
  imported: number;
  rejected: number;
  merged_duplicates: number;
  register_again: number;
}

export interface ImportReport {
  format: string;
  counts: Record<string, TypeCount>;
  totals_reconcile: boolean;
  rejected: { item: SourceRef; reason: string }[];
  unmapped: { item: SourceRef; fields: string[] }[];
  must_register_again: { item: SourceRef; rp_id: string | null; reason: string }[];
  flagged: { item: SourceRef; flags: string[] }[];
  duplicates: { kind: string; origin: string | null; username: string | null; items: SourceRef[] }[];
  passwords_checked: number;
  password_flags: { item: SourceRef; weak: boolean; reused: boolean }[];
  /** Source folder path -> items in it. Nothing is assigned until the owner picks a folder mode. */
  folders: Record<string, number>;
  notes: string[];
}

/** What a commit would do. Counts and names only. */
export interface ImportPlan {
  collection: string;
  to_save: number;
  already_present: number;
  other_password: number;
  new_collections: string[];
}

export interface ImportPreviewResult {
  format: string;
  plan: ImportPlan;
  report: ImportReport;
}

export interface ImportFailure {
  source: SourceRef;
  reason: string;
}

export interface ImportCommitResult {
  format: string;
  saved: number;
  skipped_present: number;
  failed: ImportFailure[];
  report: ImportReport;
}

/** What an export left out. Names only, never values. */
export interface ExportReport {
  items: number;
  versions_left_out: number;
  not_carried: { item: string; field: string }[];
}

export interface ExportResult {
  path: string;
  bytes: number;
  report: ExportReport;
}

/** Where an import lands. `collection` empty means the engine's default (the first vault that is not the agent's). */
export interface ImportPlace {
  collection?: string;
  folders: FolderMode;
  duplicates: DuplicateMode;
}

/** One import source. `password` and `keyFile` are sent only when the format takes them. */
export interface ImportSource {
  format: string;
  path: string;
  password?: string;
  keyFile?: string;
  place: ImportPlace;
}

const sourceBody = (source: ImportSource) => ({
  format: source.format,
  path: source.path,
  folders: source.place.folders,
  duplicates: source.place.duplicates,
  ...(source.password ? { password: source.password } : {}),
  ...(source.keyFile ? { key_file: source.keyFile } : {}),
  ...(source.place.collection ? { collection: source.place.collection } : {}),
});

/** The typed calls over an injected engine call. */
export function createMigrationClient(call: EngineCall<MigrationCommand>) {
  return {
    /** Dry run: reads and checks the file, writes nothing, and returns the plan and report. */
    preview: (source: ImportSource) =>
      call<ImportPreviewResult>("vault.import.preview", sourceBody(source)),
    /** Reads the file again and saves what is missing. Safe to run again: items already saved are skipped. */
    commit: (source: ImportSource) =>
      call<ImportCommitResult>("vault.import.commit", sourceBody(source)),
    /** Encrypts every item into a new file. `passphrase` must be at least 12 characters; the engine refuses a shorter one. */
    exportSealed: (path: string, passphrase: string, overwrite: boolean) =>
      call<ExportResult>("vault.export.sealed", { path, passphrase, overwrite }),
    /** Writes every secret in plain text. The engine refuses unless `confirm` is true, and the owner must have said yes first. */
    exportPlaintext: (kind: PlaintextKind, path: string, overwrite: boolean) =>
      call<ExportResult>("vault.export.open", { kind, path, overwrite, confirm: true }),
  };
}
export type MigrationClient = ReturnType<typeof createMigrationClient>;

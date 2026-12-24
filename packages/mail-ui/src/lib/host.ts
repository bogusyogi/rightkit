// The one host configuration: names, ids, storage keys, the email document's look and the labels.
// Call configureMailHost once, before preferences are read and before the first use of the mail store.
// It imports no store, so every module of the package can read it.
import { setHostAppName } from "../appName.js";
import { legacyHost, legacyReaderDocument } from "./hostDefaults.js";
import { defaultMailLabels, type MailLabels } from "./labels.js";

export type AppViewId = "mail" | "calendar" | "drive" | "contacts" | "tasks" | "meet";

/** Colours and font of the sandboxed email document. It is a document of its own, so the app's
 *  stylesheet cannot reach it and the values are written into it. */
export interface ReaderDocumentLook {
  fontFamily: string;
  text: string;
  background: string;
  /** Absent: the webview's own link colour. */
  link?: string;
  /** Find match background. */
  highlight: string;
  /** Current find match background. */
  highlightActive: string;
  /** Current find match text. Absent: `background`. */
  highlightActiveText?: string;
  /** The quoted-text toggle. Absent: a muted `text`. */
  quoteToggle?: string;
  /** The rule beside quoted text. Absent: a faint `text`. */
  quoteRule?: string;
}

export interface MailHostConfig {
  productName: string;
  /** `threadsInvalidated` defaults to "threads-invalidated". */
  events: { syncComplete: string; mailto: string; threadsInvalidated?: string };
  menuIds: { trayCompose: string; menuCompose: string; menuSettings: string };
  /** Custom URI scheme the host serves cached remote images under. */
  imageScheme: string;
  /** `data-*` attribute put on an image the reader will not load. */
  blockedImageAttribute: string;
  threadDragType: string;
  taskNoteTag: string;
  storageKeys: { keymap: string };
  appViews: readonly AppViewId[];
  /** Absent: the package's own look (hostDefaults.ts), read from the live theme. */
  readerDocument?: ReaderDocumentLook;
  avatarPalette: readonly string[];
  labels?: Partial<MailLabels>;
}

export type MailHost = Pick<
  MailHostConfig,
  "events" | "menuIds" | "imageScheme" | "blockedImageAttribute" | "threadDragType" | "taskNoteTag" | "storageKeys"
> & {
  appViews?: readonly AppViewId[];
  readerDocument?: ReaderDocumentLook;
  avatarPalette?: readonly string[];
  labels: Readonly<MailLabels>;
};

let current: MailHost = { ...legacyHost, labels: defaultMailLabels };
let configured = false;
let storeInUse = false;

export function mailHost(): MailHost {
  return current;
}

export function mailLabels(): Readonly<MailLabels> {
  return current.labels;
}

export function mailReaderDocument(): ReaderDocumentLook {
  return current.readerDocument ?? legacyReaderDocument();
}

/** The store calls this when it is created; a later configureMailHost is refused. */
export function markMailStoreInUse(): void {
  storeInUse = true;
}

function check(config: MailHostConfig): void {
  // The scheme, the attribute and the look are written into the email document's policy, markup
  // and style sheet.
  if (!/^[a-z][a-z0-9+.-]*$/.test(config.imageScheme)) throw new Error("Invalid image scheme");
  if (!/^data-[a-z0-9-]+$/.test(config.blockedImageAttribute)) throw new Error("Invalid blocked-image attribute");
  if (config.readerDocument && Object.values(config.readerDocument).some((value) => value !== undefined && /[<>{}]/.test(value))) {
    throw new Error("Invalid reader document value");
  }
  if (!config.storageKeys.keymap) throw new Error("Missing keymap storage key");
  if (config.avatarPalette.length === 0) throw new Error("The avatar palette is empty");
}

/** Applies at once; a refusal rejects the returned promise and changes nothing. */
export async function configureMailHost(config: MailHostConfig): Promise<void> {
  if (configured) throw new Error("Mail host is already configured");
  if (storeInUse) throw new Error("Mail host must be configured before the mail store is used");
  check(config);
  const { productName, labels, ...values } = config;
  const overrides = Object.fromEntries(Object.entries(labels ?? {}).filter(([, value]) => value !== undefined));
  current = { ...values, labels: { ...defaultMailLabels, ...overrides } };
  configured = true;
  setHostAppName(productName);
}

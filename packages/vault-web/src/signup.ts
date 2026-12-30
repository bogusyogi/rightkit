// Sign-up as the page sees it. The order, every refusal and every request body are the wasm package's `SignUpMachine`
// (`signup.rs`); this file passes actions in, carries the requests it asks for and hands the answers back.

import type { SignInFailure } from "./wasm.js";

export interface SignUpView {
  readonly stage: string;
  readonly step: 1 | 2 | 3;
  readonly email: string;
  readonly syncAddress: string | null;
  readonly localOnly: boolean;
  /** Signed in at the account site: send a refused sign-in there, never ask for a password here. */
  readonly fromSession: boolean;
  readonly error: string | null;
  /** The stable code of `error`; `other` where it has none of its own. */
  readonly errorCode: string | null;
  readonly keysHeld: boolean;
  /** The set-up steps known to be done. */
  readonly progress: readonly { readonly step: "storage" | "service" | "cleanup" | "upload"; readonly state: "done" }[];
}

export type SignUpAction =
  | { readonly kind: "view" }
  /** Start as the person signed in at the account site. */
  | { readonly kind: "session" }
  | { readonly kind: "account"; readonly email: string; readonly password: string }
  | { readonly kind: "master_password"; readonly password: string }
  | { readonly kind: "sheet_saved" }
  | { readonly kind: "later" }
  | { readonly kind: "connect" }
  | { readonly kind: "sign_in_again"; readonly password: string; readonly totp: string }
  | { readonly kind: "returned"; readonly query: string; readonly tabKey: string; readonly sealed: string }
  /** The vault is open and has an address: the worker syncs it, then says so. */
  | { readonly kind: "first_sync" }
  | { readonly kind: "leave" }
  | { readonly kind: "turn_on_sync" }
  | { readonly kind: "upgrade_worker" };

export interface SignUpReply {
  readonly view: SignUpView;
  /** Store this; give it back as `checkpoint` after a reload. */
  readonly checkpoint: string | null;
  /** Keep `tabKey` for this tab and `sealed` in the browser, then go to `url` in this tab. */
  readonly redirect?: { readonly url: string; readonly tabKey: string; readonly sealed: string };
  readonly forgetRedirect: boolean;
}

/** The generated `SignUpMachine`. Every method answers `{ view, effect, checkpoint }` as JSON. */
export interface SignUpMachineHandle {
  view(): string;
  session(): string;
  sessionAnswer(status: number, body: string): string;
  account(email: string, password: string): string;
  masterPassword(password: string): string;
  signupAnswer(status: number, body: string): string;
  sheetSaved(): string;
  later(): string;
  connect(): string;
  signInAgain(password: string, totp: string): string;
  signInAnswer(status: number, body: string): string;
  returned(query: string, tabKey: string, sealed: string, nowSeconds: number): string;
  provisionAnswer(status: number, body: string): string;
  syncAddress(core: unknown): string;
  firstSync(core: unknown, sync: unknown, fetch: unknown, nowMs: number): string;
  /** The person left the last screen. */
  leave(): string;
  turnOnSync(): string;
  upgradeWorker?(): string;
  /** The vault sign-up just made, once. */
  takeVault(): { core: unknown; persisted: string; deviceKeys: string; pin: string } | undefined;
  /** The unsaved recovery code, readable only with the vault it was made with. */
  recoveryCode(core: unknown): string;
  free(): void;
}

export interface SignUpMachineStatic {
  new (clientId: string, redirectUri: string, workerHashesJson: string, checkpoint: string | undefined): SignUpMachineHandle;
}

/** One POST. Status 0 means there was no answer. `withSession` sends the account site's cookie; the core asks for it. */
export type AccountHttp = (url: string, body: string, bearer?: string, withSession?: boolean) => Promise<{ status: number; body: string }>;

export const accountHttp: AccountHttp = async (url, body, bearer, withSession) => {
  try {
    const answer = await fetch(url, { // An empty body is a read.
    method: body === "" ? "GET" : "POST",
    headers: { ...(body === "" ? {} : { "Content-Type": "application/json" }), ...(bearer === undefined ? {} : { Authorization: `Bearer ${bearer}` }) },
    ...(body === "" ? {} : { body }), credentials: withSession === true ? "include" : "omit", redirect: "error" });
    return { status: answer.status, body: await answer.text() };
  } catch {
    return { status: 0, body: "" };
  }
};

interface Answer {
  view: SignUpView;
  checkpoint: string | null;
  effect: { kind: string; url?: string; body?: string; tabKey?: string; sealed?: string; withSession?: boolean };
}

export async function driveSignUp(machine: SignUpMachineHandle, action: SignUpAction, http: AccountHttp, nowSeconds: () => number): Promise<SignUpReply> {
  let raw: string;
  switch (action.kind) {
    case "view": raw = machine.view(); break;
    case "session": raw = machine.session(); break;
    case "account": raw = machine.account(action.email, action.password); break;
    case "master_password": raw = machine.masterPassword(action.password); break;
    case "sheet_saved": raw = machine.sheetSaved(); break;
    case "later": raw = machine.later(); break;
    case "connect": raw = machine.connect(); break;
    case "sign_in_again": raw = machine.signInAgain(action.password, action.totp); break;
    case "returned": raw = machine.returned(action.query, action.tabKey, action.sealed, nowSeconds()); break;
    // The worker runs the sync; here the page only asks where things stand.
    case "first_sync": raw = machine.view(); break;
    case "leave": raw = machine.leave(); break;
    case "turn_on_sync": raw = machine.turnOnSync(); break;
    case "upgrade_worker": raw = machine.upgradeWorker ? machine.upgradeWorker() : machine.connect(); break;
  }
  let forgetRedirect = false;
  for (;;) {
    const { view, checkpoint, effect } = JSON.parse(raw) as Answer;
    forgetRedirect ||= effect.kind === "forget_redirect";
    if (effect.kind === "session" || effect.kind === "sign_up" || effect.kind === "sign_in" || effect.kind === "provision") {
      const answer = await http(effect.url ?? "", effect.body ?? "", undefined, effect.withSession);
      raw = effect.kind === "session" ? machine.sessionAnswer(answer.status, answer.body)
        : effect.kind === "sign_up" ? machine.signupAnswer(answer.status, answer.body)
        : effect.kind === "sign_in" ? machine.signInAnswer(answer.status, answer.body)
        : machine.provisionAnswer(answer.status, answer.body);
      continue;
    }
    return {
      view,
      checkpoint,
      forgetRedirect,
      ...(effect.kind === "redirect" ? { redirect: { url: effect.url ?? "", tabKey: effect.tabKey ?? "", sealed: effect.sealed ?? "" } } : {}),
    };
  }
}

/** The generated `SignInMachine` (`signin.rs`). Each request is `{ url, bearer, body }` as JSON. */
/** Where this browser stands at the account site, and as whom. The words and the next screen are the app's. */
export interface AccountSession {
  readonly state: "with_vault" | "without_vault" | "signed_out" | "email_unverified" | "rate_limited" | "identity_unavailable" | "offline";
  readonly email: string | null;
  readonly syncAddress: string | null;
}

export interface SignInMachineHandle {
  sessionRequest(): string;
  sessionAnswer(status: number, body: string): string;
  accountRequest(email: string, password: string, totp: string): string;
  bindEmailRequest?(email: string, password: string, totpSeed: string | undefined): string;
  accountAnswer(status: number, body: string): string;
  challengeRequest(): string;
  challengeAnswer(status: number, body: string, master: string): string;
  proveAnswer(status: number, body: string): void;
  headerRequest(): string;
  headerAnswer(status: number, body: string, master: string): string;
  enrollAnswer(status: number): void;
  /** Why the last step of the master password failed. */
  failure?(): SignInFailure | undefined;
  takeVault(): { core: unknown; persisted: string; deviceKeys: string; pin: string; address: string } | undefined;
  free(): void;
}

export interface SignInMachineStatic {
  new (): SignInMachineHandle;
  accountRequest?(email: string, password: string, totp: string): string;
  providerBegin?(provider: string, clientId: string, redirectUri: string): string;
  providerReturned?(callback: string, tabKey: string, sealed: string): string;
}

/** Keep `tabKey` for this tab and `sealed` in the browser, then go to `url` in this tab. */
export interface ProviderRedirect {
  readonly url: string;
  readonly tabKey: string;
  readonly sealed: string;
}

/** The generated `RecoveryMachine` (`recovery.rs`, Contracts 1.2 + 1.4 + R9). */
export interface RecoveryMachineHandle {
  /** The account the Cloudflare proof named. */
  accountId(): string;
  cfAnswer(status: number, body: string): void;
  prfSaltHex?(): string;
  accountAnswer(status: number, body: string): string;
  bindEmailRequest(email: string, password: string, totpSeed: string | undefined): string;
  bindSessionRequest(): string;
  bindSessionAnswer(status: number, body: string): string;
  bindAnswer(status: number, body: string): string;
  beginOpenWithCode(recoveryCode: string, newPassword: string): string;
  beginOpenWithPrf(output: Uint8Array, newPassword: string): string;
  stepOpen(status: number, body: string): string;
  takeVault(): { core: unknown; persisted: string; deviceKeys: string; pin: string; address: string; newRecoveryCode: string } | undefined;
  free(): void;
}

export interface RecoveryMachineStatic {
  new (): RecoveryMachineHandle;
  cfConsent(cloudflareClientId: string, redirectUri: string): string;
  cfReturned(query: string, tabKey: string, sealed: string, redirectUri: string): string;
}

async function post(request: string, http: AccountHttp): Promise<{ status: number; body: string }> {
  const { url, bearer, body, withSession } = JSON.parse(request) as { url: string; bearer: string | null; body: string; withSession?: boolean };
  return http(url, body, bearer ?? undefined, withSession);
}

/** Level 1 from the account site's session: who is signed in here, and has that account a vault? */
export async function signInSession(machine: SignInMachineHandle, http: AccountHttp): Promise<AccountSession> {
  const answer = await post(machine.sessionRequest(), http);
  return JSON.parse(machine.sessionAnswer(answer.status, answer.body)) as AccountSession;
}

/** R9 recovery: give the vault to the person signed in at the account site. */
export async function recoverBindSession(machine: RecoveryMachineHandle, http: AccountHttp): Promise<{ syncAddress: string | null }> {
  const answer = await post(machine.bindSessionRequest(), http);
  return JSON.parse(machine.bindSessionAnswer(answer.status, answer.body)) as { syncAddress: string | null };
}

/** Level 1: finds the vault's address. */
export async function signInAccount(machine: SignInMachineHandle, email: string, password: string, totp: string, http: AccountHttp): Promise<{ syncAddress: string | null }> {
  const answer = await post(machine.accountRequest(email, password, totp), http);
  return JSON.parse(machine.accountAnswer(answer.status, answer.body)) as { syncAddress: string | null };
}

/** "Continue with Google / Apple": the core makes the address, the state and the nonce. */
export function signInProviderBegin(staticHandle: SignInMachineStatic, provider: string, clientId: string, redirectUri: string): ProviderRedirect {
  if (staticHandle.providerBegin === undefined) throw new Error("abi: The vault core and this web build do not match.");
  return JSON.parse(staticHandle.providerBegin(provider, clientId, redirectUri)) as ProviderRedirect;
}

/** The provider's answer: the core checks it and builds the sign-in request; finds the vault's address. */
export async function signInProviderReturned(
  machine: SignInMachineHandle,
  staticHandle: SignInMachineStatic,
  callback: string,
  tabKey: string,
  sealed: string,
  http: AccountHttp,
): Promise<{ syncAddress: string | null }> {
  if (staticHandle.providerReturned === undefined) throw new Error("abi: The vault core and this web build do not match.");
  const answer = await post(staticHandle.providerReturned(callback, tabKey, sealed), http);
  return JSON.parse(machine.accountAnswer(answer.status, answer.body)) as { syncAddress: string | null };
}

/** Level 1 email + password rebind using an active level-1 session. */
export async function signInBindEmail(
  machine: SignInMachineHandle,
  email: string,
  password: string,
  totpSeed: string | undefined,
  http: AccountHttp,
): Promise<{ syncAddress: string | null }> {
  if (machine.bindEmailRequest === undefined) throw new Error("abi: The vault core and this web build do not match.");
  const answer = await post(machine.bindEmailRequest(email, password, totpSeed), http);
  return JSON.parse(machine.accountAnswer(answer.status, answer.body)) as { syncAddress: string | null };
}

/** R9 recovery: prove Cloudflare ownership to obtain a recovery ticket. */
export async function recoverCfReturned(
  staticHandle: RecoveryMachineStatic,
  machine: RecoveryMachineHandle,
  query: string,
  tabKey: string,
  sealed: string,
  redirectUri: string,
  http: AccountHttp,
): Promise<void> {
  const answer = await post(staticHandle.cfReturned(query, tabKey, sealed, redirectUri), http);
  machine.cfAnswer(answer.status, answer.body);
}

/** R9 recovery: rebind email/password login under the recovery ticket. */
export async function recoverBindEmail(
  machine: RecoveryMachineHandle,
  email: string,
  password: string,
  totpSeed: string | undefined,
  http: AccountHttp,
): Promise<{ syncAddress: string | null }> {
  const answer = await post(machine.bindEmailRequest(email, password, totpSeed), http);
  return JSON.parse(machine.bindAnswer(answer.status, answer.body)) as { syncAddress: string | null };
}

/** What is held when the master password is forgotten: the printed code, or the recovery passkey's PRF output. */
export type RecoveryUnlock =
  | { readonly method: "code"; readonly secret: string }
  | { readonly method: "prf"; readonly output: Uint8Array };

/** R9 + Contracts 1.2/1.4 recovery: Rust drives every Worker step; TypeScript only sends the request it is handed. */
export async function recoverOpenVault(
  machine: RecoveryMachineHandle,
  unlock: RecoveryUnlock,
  newPassword: string,
  http: AccountHttp,
): Promise<void> {
  interface Step {
    readonly done: boolean;
    readonly request?: { readonly url: string; readonly bearer: string | null; readonly body: string };
  }
  const initial = unlock.method === "prf"
    ? machine.beginOpenWithPrf(unlock.output, newPassword)
    : machine.beginOpenWithCode(unlock.secret, newPassword);
  let step = JSON.parse(initial) as Step;
  while (!step.done && step.request !== undefined) {
    const answer = await http(step.request.url, step.request.body, step.request.bearer ?? undefined);
    step = JSON.parse(machine.stepOpen(answer.status, answer.body)) as Step;
  }
}

/** Level 2: proves the master password to the vault's server. */
export async function signInProve(machine: SignInMachineHandle, master: string, http: AccountHttp): Promise<void> {
  const challenge = await post(machine.challengeRequest(), http);
  const proof = machine.challengeAnswer(challenge.status, challenge.body, master);
  const answer = await post(proof, http);
  machine.proveAnswer(answer.status, answer.body);
}

/** Level 2, after the proof: opens the vault from the server's header and adds this browser to the device list. */
export async function signInJoin(machine: SignInMachineHandle, master: string, http: AccountHttp): Promise<void> {
  const header = await post(machine.headerRequest(), http);
  const enroll = await post(machine.headerAnswer(header.status, header.body, master), http);
  machine.enrollAnswer(enroll.status);
}

/** The generated recovery sheet calls (`sheet.rs`). */
export interface RecoverySheetBindings {
  recovery_sheet(email: string, code: string): { text: string };
  recovery_sheet_pdf(email: string, code: string): Uint8Array<ArrayBuffer>;
}

export interface RecoverySheetData {
  readonly code: string;
  readonly text: string;
  readonly pdf: Uint8Array<ArrayBuffer>;
}

import type { DaemonConfig } from "../types.js";

export type AccountKind = "subscription" | "api_key";

export interface Account {
  id: string;
  kind: AccountKind;
  provider: string;
  label: string;
  email: string | null;
  organization: string | null;
  fingerprint?: string | null;
  ready: boolean;
  platform?: "bedrock" | "vertex" | null;
  source?: string | null;
  folder?: string | null;
}

export interface ClaudeFolder {
  path: string;
  linked: boolean;
  label: string | null;
  email: string | null;
  organization: string | null;
  platform: "bedrock" | "vertex" | null;
}

export type RateLimitStatus = "allowed" | "warning" | "rejected";

export interface RateLimitEvent {
  sessionId: string | null;
  provider: string;
  account: string;
  accountId: string | null;
  accountKind: AccountKind | null;
  email: string | null;
  organization: string | null;
  status: RateLimitStatus;
  rateLimitType: string | null;
  resetsAt: number | null;
  utilization: number | null;
}

export interface AccountSelection {
  accountId: string | null;
  source: "session" | "project" | "none";
  account: Account | null;
  unavailable: boolean;
}

const str = (v: unknown): string | null => (typeof v === "string" && v.trim() ? v : null);

function parseKind(v: unknown): AccountKind | null {
  return v === "subscription" || v === "api_key" ? v : null;
}

function kindFromId(id: string): AccountKind | null {
  const head = id.split("/")[0];
  return head === "subscription" || head === "api_key" ? head : null;
}

export function parseAccount(raw: unknown): Account | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const id = str(r.id);
  if (!id) return null;
  const kind = parseKind(r.kind) ?? kindFromId(id);
  if (!kind) return null;
  return {
    id,
    kind,
    provider: str(r.provider) ?? "claude",
    label: str(r.label) ?? str(r.email) ?? id,
    email: kind === "api_key" ? null : str(r.email),
    organization: str(r.organization),
    fingerprint: str(r.fingerprint),
    ready: r.ready === true,
    platform: r.platform === "bedrock" || r.platform === "vertex" ? r.platform : null,
    source: str(r.source),
    folder: str(r.folder),
  };
}

export function parseAccountList(raw: unknown): Account[] {
  const list = Array.isArray(raw)
    ? raw
    : raw && typeof raw === "object" && Array.isArray((raw as { accounts?: unknown }).accounts)
      ? (raw as { accounts: unknown[] }).accounts
      : [];
  return list.flatMap((item) => {
    const account = parseAccount(item);
    return account ? [account] : [];
  });
}

export function parseRateLimitEvent(raw: unknown): RateLimitEvent | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const account = str(r.account);
  if (!account) return null;
  const s = str(r.status);
  const status: RateLimitStatus =
    s === "rejected"
      ? "rejected"
      : s === "allowed_warning" || s === "warning"
        ? "warning"
        : "allowed";
  let resetsAt: number | null = null;
  if (typeof r.resetsAt === "number" && Number.isFinite(r.resetsAt)) {
    resetsAt = r.resetsAt < 1e12 ? r.resetsAt * 1000 : r.resetsAt;
  } else if (typeof r.resetsAt === "string") {
    const t = Date.parse(r.resetsAt);
    resetsAt = Number.isNaN(t) ? null : t;
  }
  const utilization =
    typeof r.utilization === "number" && Number.isFinite(r.utilization) ? r.utilization : null;
  const accountId = str(r.accountId);
  const accountKind = parseKind(r.accountKind) ?? (accountId ? kindFromId(accountId) : null);
  return {
    sessionId: str(r.sessionId),
    provider: str(r.provider) ?? "claude",
    account,
    accountId,
    accountKind,
    email: accountKind === "api_key" ? null : str(r.email),
    organization: str(r.organization),
    status,
    rateLimitType: str(r.rateLimitType),
    resetsAt,
    utilization,
  };
}

export function accountForRateLimit(accounts: Account[], event: RateLimitEvent): Account | null {
  if (event.accountId) {
    const byId = accounts.find((a) => a.id === event.accountId);
    if (byId) return byId;
  }
  const provider = event.provider.toLowerCase();
  return (
    accounts.find(
      (a) =>
        a.provider.toLowerCase() === provider &&
        (a.label === event.account ||
          a.email === event.account ||
          a.id.endsWith(`/${event.account}`)),
    ) ?? null
  );
}

const baseUrl = (config: DaemonConfig) => config.url.replace(/\/+$/, "");

export class AccountsRequestError extends Error {
  readonly status: number;
  readonly code: string | null;
  readonly body: Record<string, unknown> | null;

  constructor(
    message: string,
    status: number,
    code: string | null,
    body: Record<string, unknown> | null,
  ) {
    super(message);
    this.name = "AccountsRequestError";
    this.status = status;
    this.code = code;
    this.body = body;
  }
}

export const ACCOUNT_HOME_MISMATCH = "account_home_mismatch";

export interface AccountHomeConflict {
  requestedAccountId: string | null;
  currentAccountId: string | null;
}

export function accountHomeConflict(error: unknown): AccountHomeConflict | null {
  if (!(error instanceof AccountsRequestError) || error.code !== ACCOUNT_HOME_MISMATCH) return null;
  return {
    requestedAccountId: str(error.body?.requestedAccountId),
    currentAccountId: str(error.body?.currentAccountId),
  };
}

async function accountsRequest(
  config: DaemonConfig,
  method: string,
  path: string,
  body?: unknown,
): Promise<unknown> {
  const headers: Record<string, string> = {};
  if (config.token) headers.authorization = `Bearer ${config.token}`;
  if (body !== undefined) headers["content-type"] = "application/json";
  const response = await fetch(`${baseUrl(config)}${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) {
    let detail = "";
    let parsedBody: Record<string, unknown> | null = null;
    try {
      const parsed = (await response.json()) as Record<string, unknown>;
      parsedBody = parsed && typeof parsed === "object" ? parsed : null;
      detail = typeof parsed.error === "string" ? `: ${parsed.error}` : "";
    } catch {
    }
    throw new AccountsRequestError(
      `${method} ${path.split("?")[0]} failed (${response.status})${detail}`,
      response.status,
      str(parsedBody?.code),
      parsedBody,
    );
  }
  try {
    return await response.json();
  } catch {
    return null;
  }
}

export async function fetchAccounts(config: DaemonConfig): Promise<Account[]> {
  return parseAccountList(await accountsRequest(config, "GET", "/accounts"));
}

export async function addApiKeyAccount(
  config: DaemonConfig,
  input: { label: string; provider: string; apiKey: string },
): Promise<Account | null> {
  const raw = await accountsRequest(config, "POST", "/accounts/api-key", input);
  return parseAccount((raw as { account?: unknown } | null)?.account);
}

export async function discoverClaudeFolders(config: DaemonConfig): Promise<ClaudeFolder[]> {
  const raw = (await accountsRequest(config, "GET", "/accounts/discover")) as {
    folders?: unknown;
  } | null;
  const rows = Array.isArray(raw?.folders) ? raw.folders : [];
  return rows.flatMap((row) => {
    if (!row || typeof row !== "object") return [];
    const r = row as Record<string, unknown>;
    const path = str(r.path);
    if (!path) return [];
    return [
      {
        path,
        linked: r.linked === true,
        label: str(r.label),
        email: str(r.email),
        organization: str(r.organization),
        platform: r.platform === "bedrock" || r.platform === "vertex" ? r.platform : null,
      },
    ];
  });
}

export async function linkClaudeFolder(
  config: DaemonConfig,
  input: { label: string; path: string },
): Promise<Account | null> {
  const raw = await accountsRequest(config, "POST", "/accounts/linked", {
    provider: "claude",
    ...input,
  });
  return parseAccount((raw as { account?: unknown } | null)?.account);
}

export async function unlinkClaudeFolder(config: DaemonConfig, label: string): Promise<void> {
  await accountsRequest(config, "DELETE", `/accounts/linked/claude/${encodeURIComponent(label)}`);
}

export async function removeApiKeyAccount(config: DaemonConfig, accountId: string): Promise<void> {
  const [kind, provider, slug] = accountId.split("/");
  if (kind !== "api_key" || !provider || !slug) throw new Error("Not an API-key account id");
  await accountsRequest(
    config,
    "DELETE",
    `/accounts/api-key/${encodeURIComponent(provider)}/${encodeURIComponent(slug)}`,
  );
}

export async function fetchAccountSelection(
  config: DaemonConfig,
  query: { sessionId?: string | null; project?: string | null },
): Promise<AccountSelection> {
  const params = new URLSearchParams();
  if (query.sessionId) params.set("sessionId", query.sessionId);
  if (query.project) params.set("project", query.project);
  const qs = params.toString();
  const raw = (await accountsRequest(
    config,
    "GET",
    `/accounts/selection${qs ? `?${qs}` : ""}`,
  )) as Record<string, unknown> | null;
  const source = raw?.source === "session" || raw?.source === "project" ? raw.source : "none";
  return {
    accountId: str(raw?.accountId),
    source,
    account: parseAccount(raw?.account),
    unavailable: raw?.unavailable === true,
  };
}

export async function putSessionAccount(
  config: DaemonConfig,
  sessionId: string,
  accountId: string | null,
  options: { threadStarted?: boolean } = {},
): Promise<void> {
  await accountsRequest(config, "PUT", `/accounts/session/${encodeURIComponent(sessionId)}`, {
    accountId,
    ...(options.threadStarted === undefined ? {} : { threadStarted: options.threadStarted }),
  });
}

export type AuthMethod =
  | "subscription"
  | "api_key"
  | "api_key_env"
  | "oauth_token_env"
  | "ambient_login"
  | "unavailable";

export interface SessionAuthMethod {
  provider: string;
  method: AuthMethod;
  accountId: string | null;
  label: string | null;
  strippedEnv: string[];
  warnings: string[];
}

const AUTH_METHODS: AuthMethod[] = [
  "subscription",
  "api_key",
  "api_key_env",
  "oauth_token_env",
  "ambient_login",
  "unavailable",
];

export function parseSessionAuthMethod(raw: unknown): SessionAuthMethod | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const method = AUTH_METHODS.find((m) => m === r.method);
  if (!method) return null;
  const strings = (v: unknown): string[] =>
    Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.length > 0) : [];
  return {
    provider: str(r.provider) ?? "claude",
    method,
    accountId: str(r.accountId),
    label: str(r.label),
    strippedEnv: strings(r.strippedEnv),
    warnings: strings(r.warnings),
  };
}

export async function fetchSessionAuthMethod(
  config: DaemonConfig,
  sessionId: string,
): Promise<SessionAuthMethod | null> {
  const raw = (await accountsRequest(
    config,
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/driver/status`,
  )) as { auth?: unknown } | null;
  return parseSessionAuthMethod(raw?.auth);
}

const AUTH_METHOD_TEXT: Record<AuthMethod, string> = {
  subscription: "Subscription login",
  api_key: "API key account",
  api_key_env: "API key from the environment",
  oauth_token_env: "OAuth token from the environment",
  ambient_login: "The CLI's own login",
  unavailable: "Unavailable",
};

export function describeAuthMethod(auth: SessionAuthMethod): string {
  return [AUTH_METHOD_TEXT[auth.method], auth.label].filter(Boolean).join(" · ");
}

export async function putProjectDefaultAccount(
  config: DaemonConfig,
  project: string,
  accountId: string | null,
): Promise<void> {
  await accountsRequest(config, "PUT", "/accounts/project-default", { project, accountId });
}

export function buildHandoffSummary(
  messages: { $kind: string; content?: unknown }[],
  cappedLabel: string,
  limit = 8,
): string {
  const turns = messages
    .filter((m) => (m.$kind === "user" || m.$kind === "assistant") && typeof m.content === "string")
    .slice(-limit)
    .map((m) => {
      const text = (m.content as string).trim().replace(/\s+/g, " ");
      const clipped = text.length > 600 ? `${text.slice(0, 600)}...` : text;
      return `${m.$kind === "user" ? "User" : "Assistant"}: ${clipped}`;
    });
  return [
    `Continuing from a previous session whose account (${cappedLabel}) hit its usage limit.`,
    turns.length ? "Recent conversation:" : "No prior conversation was recorded.",
    ...turns,
    "Pick up where it left off.",
  ].join("\n");
}

export const accountKindLabel = (kind: AccountKind): string =>
  kind === "subscription" ? "Subscription" : "API key";

/** The cloud platform's name; null for an account or folder signed in without one. */
export const cloudPlatformLabel = (platform: Account["platform"] | undefined): string | null =>
  platform === "bedrock" ? "Amazon Bedrock" : platform === "vertex" ? "Google Vertex AI" : null;

export const accountMethodLabel = (account: Pick<Account, "kind" | "platform">): string =>
  cloudPlatformLabel(account.platform) ?? accountKindLabel(account.kind);

export interface PickerAccountGroup {
  account: Account;
  heading: string;
  models: { id: string; label: string }[];
}
export interface PickerProviderGroup {
  provider: string;
  providerLabel: string;
  accounts: PickerAccountGroup[];
}

export const isClaudeProvider = (p: string): boolean =>
  p.toLowerCase() === "claude" || p.toLowerCase() === "anthropic";

const providerLabel = (p: string) => {
  const key = p.toLowerCase();
  return key === "claude" ? "Claude" : key === "codex" ? "Codex" : p;
};

export function groupPickerAccounts(
  accounts: Account[],
  models: { id: string; label: string }[],
): PickerProviderGroup[] {
  const byProvider = new Map<string, PickerAccountGroup[]>();
  for (const account of accounts) {
    const key = isClaudeProvider(account.provider) ? "claude" : account.provider.toLowerCase();
    const name = [
      account.label,
      account.email && account.email !== account.label ? account.email : null,
    ]
      .filter(Boolean)
      .join(" · ");
    const list = byProvider.get(key) ?? [];
    list.push({ account, heading: `${name} (${accountMethodLabel(account)})`, models });
    byProvider.set(key, list);
  }
  return [...byProvider.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([provider, accts]) => ({
      provider,
      providerLabel: providerLabel(provider),
      accounts: accts,
    }));
}

export function formatCapUntil(resetsAt: number | null, now = Date.now()): string {
  if (resetsAt === null) return "later";
  const d = new Date(resetsAt);
  const sameDay = d.toDateString() === new Date(now).toDateString();
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return sameDay ? time : `${d.toLocaleDateString([], { month: "short", day: "numeric" })} ${time}`;
}

/** The account a conflicting chat could be restarted on, by its label or else its id. */
export function accountSwitchTarget(
  conflict: AccountHomeConflict | null,
  accounts: readonly Account[],
): { accountId: string; name: string } | null {
  if (!conflict?.requestedAccountId) return null;
  const accountId = conflict.requestedAccountId;
  return { accountId, name: accounts.find((account) => account.id === accountId)?.label ?? accountId };
}

/** Only a folder the person added can be removed; other accounts are not the host's to drop. */
export function isRemovableAccount(account: Pick<Account, "source">): boolean {
  return account.source === "linked";
}

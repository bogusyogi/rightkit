// The fill transaction: the one order every login, code, card and identity fill follows. The order, the frame re-reads and
// the refusals are the core's; the app supplies the ports and the steps.
import type { FillTarget } from "./frames.js";
import { type LockState, type Operation } from "./lockdown.js";
import { core, loadCore } from "./loader.js";
import type { PageReport } from "./login.js";

// How long an owner's approval may take, and how often the answer is asked again while it is pending.
export const APPROVAL_WAIT_MS = 120_000;
export const APPROVAL_POLL_MS = 1_000;

// What the transaction needs from the app. Every method may throw a Refusal.
export interface FillPorts {
  // A monotonic clock in milliseconds, for the freshness rules.
  now(): number;
  // A fresh answer from the engine, applied to the app's own state.
  confirm(): Promise<LockState>;
  // Refuses ("focus_changed") unless this tab is the one in front.
  activeTab(tabId: number): Promise<void>;
  // The browser's report of where a fill would go now, verified by the core.
  target(tabId: number): Promise<FillTarget>;
  // Optionally load the packaged page agent into the exact document before any host secret request.
  preparePage?(target: FillTarget): Promise<void>;
  // The page's forms as they are now, checked by the core.
  describePage(tabId: number, documentId: string): Promise<PageReport>;
}

// What one kind of fill does at each step.
export interface FillSpec<Answer, Step> {
  precheck(page: PageReport, target: FillTarget): void;
  ask(target: FillTarget): Promise<Answer>;
  check(answer: Answer): void;
  plan(pages: { before: PageReport; after: PageReport }, target: FillTarget, answer: Answer): Step;
  deliver(target: FillTarget, step: Step): Promise<void>;
}

export async function requireOpen(ports: FillPorts, _operation: Operation): Promise<LockState> {
  await loadCore();
  return (await core.require_open_with(ports)) as LockState;
}

export async function untilApproved<T>(
  ports: FillPorts,
  _operation: Operation,
  tabId: number,
  before: FillTarget,
  ask: () => Promise<T>,
  waitMs?: number,
  pollMs?: number,
): Promise<T> {
  await loadCore();
  return (await core.until_approved_with(ports, tabId, before, ask, waitMs, pollMs)) as T;
}

export async function fillTransaction<Answer, Step>(
  ports: FillPorts,
  tabId: number,
  _operation: Operation,
  spec: FillSpec<Answer, Step>,
): Promise<void> {
  await loadCore();
  await core.fill_transaction(ports, tabId, spec);
}

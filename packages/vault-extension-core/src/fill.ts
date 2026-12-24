// The fill transaction: the one order every login, card and identity fill follows. The app supplies the ports (a fresh answer
// from the engine, the browser's report of the place, the page's description) and the host and page calls; the order of
// the checks, the frame re-reads and the refusals is decided here. Pure: no browser API is called by this module.
//
// Order: lockdown, tab in front, place, page description, precheck, host answer (the secret or the reveal), lockdown
// again and unchanged, tab in front, place unchanged, answer check, page description again, place re-read after the final
// description, plan, deliver. Nothing is delivered unless every step passed, and a refusal never delivers anything.

import { type FillTarget, frameChanged } from "./frames.js";
import { type LockState, type Operation, guard, unchanged } from "./lockdown.js";
import type { PageReport } from "./login.js";
import { Refusal } from "./refusal.js";

// How long an owner's approval may take, and how often the answer is asked again while it is pending.
export const APPROVAL_WAIT_MS = 120_000;
export const APPROVAL_POLL_MS = 1_000;

// What the transaction needs from the app. Every method may throw a Refusal.
export interface FillPorts {
  // A monotonic clock in milliseconds, for the freshness rules.
  now(): number;
  // A fresh answer from the engine, applied to the app's own state. Asked again for every operation.
  confirm(): Promise<LockState>;
  // Refuses ("focus_changed") unless this tab is the one in front.
  activeTab(tabId: number): Promise<void>;
  // The browser's report of where a fill would go now, verified by the core.
  target(tabId: number): Promise<FillTarget>;
  // Optionally load the packaged page agent into the exact document before any host secret request.
  preparePage?(target: FillTarget): Promise<void>;
  // The page's forms as the content script reports them now, checked by the core.
  describePage(tabId: number, documentId: string): Promise<PageReport>;
}

// What one kind of fill does at each step. The transaction calls them in the order of the module comment.
export interface FillSpec<Answer, Step> {
  // Refuses, before any secret is asked for, unless the page as it is now has a place this fill goes to.
  precheck(page: PageReport, target: FillTarget): void;
  // Asks the host for the owner's item. Runs once, after the precheck.
  ask(target: FillTarget): Promise<Answer>;
  // Refuses an answer that cannot be used. Runs after the frame check, before the page is described again.
  check(answer: Answer): void;
  // Chooses what to write from the page as it is after the final description, for the place as it is after the final
  // re-read. Refuses with a Refusal.
  plan(pages: { before: PageReport; after: PageReport }, target: FillTarget, answer: Answer): Step;
  // Writes the planned step into the page.
  deliver(target: FillTarget, step: Step): Promise<void>;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// The lockdown check for one operation: a fresh confirmation and the verdict on it. Throws Refusal with the reason.
export async function requireOpen(ports: FillPorts, operation: Operation): Promise<LockState> {
  const state = await ports.confirm();
  const verdict = guard(state, operation, ports.now());
  if (!verdict.allow) throw new Refusal(verdict.reason);
  return state;
}

// Asks the host again while the owner has not answered in the app. The ask throws Refusal("approval_pending") to wait.
// Each wait is a new lockdown check, a new tab check and a new frame check: a lock, a focus change or a moved page stops it.
export async function untilApproved<T>(
  ports: FillPorts,
  operation: Operation,
  tabId: number,
  before: FillTarget,
  ask: () => Promise<T>,
  waitMs: number = APPROVAL_WAIT_MS,
  pollMs: number = APPROVAL_POLL_MS,
): Promise<T> {
  const deadline = ports.now() + waitMs;
  for (;;) {
    try {
      return await ask();
    } catch (error) {
      if (!(error instanceof Refusal) || error.code !== "approval_pending") throw error;
      if (ports.now() >= deadline) throw new Refusal("approval_timeout");
    }
    await sleep(pollMs);
    await requireOpen(ports, operation);
    await ports.activeTab(tabId);
    const again = await ports.target(tabId);
    const changed = frameChanged(before, again);
    if (changed !== null) throw new Refusal(changed);
  }
}

// Runs one fill. `operation` is the lockdown operation it is checked as ("fill" for a login, "reveal" for a card or an
// identity). Any refusal stops the fill before the write, and the answer from the host is dropped with the call.
export async function fillTransaction<Answer, Step>(
  ports: FillPorts,
  tabId: number,
  operation: Operation,
  spec: FillSpec<Answer, Step>,
): Promise<void> {
  const first = await requireOpen(ports, operation);
  await ports.activeTab(tabId);
  const before = await ports.target(tabId);
  if (ports.preparePage) await ports.preparePage(before);
  const pageBefore = await ports.describePage(tabId, before.documentId);
  spec.precheck(pageBefore, before);
  // The host took time from here. The agent may have started, and the page may not be the page asked about any more.
  const answer = await spec.ask(before);
  const second = await requireOpen(ports, operation);
  if (!unchanged(first, second)) throw new Refusal("locked");
  await ports.activeTab(tabId);
  const after = await ports.target(tabId);
  const changed = frameChanged(before, after);
  if (changed !== null) throw new Refusal(changed);
  spec.check(answer);
  const pageAfter = await ports.describePage(tabId, after.documentId);
  // The place is read once more after the final description: the write goes to this one, and it must be the same place.
  const still = await ports.target(tabId);
  if (frameChanged(before, still) !== null) throw new Refusal("navigated");
  const step = spec.plan({ before: pageBefore, after: pageAfter }, still, answer);
  await spec.deliver(still, step);
}

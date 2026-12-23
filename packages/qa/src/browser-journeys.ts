import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import type { DevServer } from './devserver.js';
import { QaBrowserSession, type ConsoleEntry, type QaPage, type ViewportOptions } from './page.js';

/** One journey of a browser run. `run` drives the page it is given and asserts what it expects. */
export interface BrowserJourney {
  name: string;
  run(context: { page: QaPage; assert: typeof assert }): unknown | Promise<unknown>;
}

/** What `launchBrowser` returns. Its `close()` receipt is recorded; a non-empty `leftoverPids` fails the run. */
export interface BrowserHandle {
  wsEndpoint: string;
  close(): Promise<unknown>;
}

export interface BrowserJourneyLog {
  info(message: string): void;
  error(message: string): void;
}

export interface BrowserJourneyResult {
  journey: string;
  status: 'passed' | 'failed';
  error?: string;
  errors?: ConsoleEntry[];
  state?: unknown;
  elapsedMs?: number;
}

export interface RunBrowserJourneysOptions {
  journeys: BrowserJourney[];
  /** Runs only the journey with this name. An unknown name throws before anything starts. */
  filter?: string;
  /** Starts the dev server the journeys run against. Its `stop()` leftovers fail the run. */
  startServer: () => Promise<Pick<DevServer, 'url' | 'stop'>>;
  /** Starts the browser. The caller owns the launcher, so this package does not depend on a Chrome package. */
  launchBrowser: () => Promise<BrowserHandle>;
  /** The URL each journey opens, from the dev server's base URL. */
  pageUrl: (baseUrl: string) => string;
  /** Default 1280 x 800 at scale 1. */
  viewport?: ViewportOptions;
  /** Created if missing. `results.json` is written here in every case, including setup failure. */
  outDir: string;
  /** The `coverage` sentence written into `results.json`. */
  coverage: string;
  /** Product label: the log prefix is its lowercase form, and the unknown-filter message uses it as written. */
  label: string;
  /** Default: console. */
  log?: BrowserJourneyLog;
}

export interface BrowserJourneysRun {
  /** False when any journey, the setup, a page, the session, the browser or the server failed or left processes behind. */
  ok: boolean;
  results: BrowserJourneyResult[];
  chromeReceipt: unknown;
  devLeftover: number[];
  outDir: string;
}

function leftoverCount(receipt: unknown): number {
  const pids = (receipt as { leftoverPids?: unknown } | null | undefined)?.leftoverPids;
  return Array.isArray(pids) ? pids.length : 0;
}

/**
 * Starts the dev server and the browser, runs each selected journey on its own page, and tears everything down.
 * A journey fails on any thrown error, any console error or uncaught exception, or a failed page close. Each failure
 * keeps the console errors and the page's URL and text. The caller sets the process exit code from `ok`.
 */
export async function runBrowserJourneys(options: RunBrowserJourneysOptions): Promise<BrowserJourneysRun> {
  const { journeys, filter, startServer, launchBrowser, pageUrl, outDir, coverage, label } = options;
  const log: BrowserJourneyLog = options.log ?? {
    info: (message) => console.log(message),
    error: (message) => console.error(message),
  };
  const viewport = options.viewport ?? { width: 1280, height: 800, deviceScaleFactor: 1 };
  const tag = `[${label.toLowerCase()}-qa]`;
  const selected = filter ? journeys.filter((journey) => journey.name === filter) : journeys;
  assert(selected.length > 0, `Unknown ${label} journey: ${filter}`);
  await mkdir(outDir, { recursive: true });

  const results: BrowserJourneyResult[] = [];
  let ok = true;
  let dev: Pick<DevServer, 'url' | 'stop'> | undefined;
  let chrome: BrowserHandle | undefined;
  let session: QaBrowserSession | undefined;
  let chromeReceipt: unknown = null;
  let devLeftover: number[] = [];
  try {
    dev = await startServer();
    chrome = await launchBrowser();
    session = await QaBrowserSession.connect(chrome.wsEndpoint);

    for (const journey of selected) {
      const started = Date.now();
      log.info(`${tag} ${journey.name}`);
      let page: QaPage | undefined;
      const errors: ConsoleEntry[] = [];
      const drain = (target: QaPage) => {
        for (const entry of target.consoleEntries()) if (entry.type === 'error' || entry.type === 'exception') errors.push(entry);
        target.clearConsoleEntries();
      };
      try {
        page = await session.newPage();
        await page.setViewport(viewport);
        await page.goto(pageUrl(dev.url), { waitUntil: 'domcontentloaded', timeout: 60_000 });
        await journey.run({ page, assert });
        drain(page);
        assert.deepEqual(errors, [], 'Console errors or uncaught exceptions during the journey');
        results.push({ journey: journey.name, status: 'passed', elapsedMs: Date.now() - started });
        log.info(`${tag} PASS ${journey.name}`);
      } catch (error) {
        let state: unknown = null;
        if (page) {
          try { drain(page); } catch (drainError) { log.error(`${tag} console drain failed: ${drainError}`); }
          state = await page.evaluate('({ url: location.href, text: document.body?.innerText?.slice(0, 2000) })').catch(() => null);
        }
        results.push({ journey: journey.name, status: 'failed', error: String((error as Error)?.stack ?? error), errors, state, elapsedMs: Date.now() - started });
        log.error(`${tag} FAIL ${journey.name}: ${(error as Error)?.stack ?? error}`);
        ok = false;
      } finally {
        try { await page?.close(); } catch (closeError) { ok = false; log.error(`${tag} page close failed: ${closeError}`); }
      }
    }
  } catch (error) {
    results.push({ journey: '(setup)', status: 'failed', error: String((error as Error)?.stack ?? error) });
    log.error(`${tag} setup failed: ${(error as Error)?.stack ?? error}`);
    ok = false;
  } finally {
    try { await session?.close(); } catch (sessionError) { ok = false; log.error(`${tag} session close failed: ${sessionError}`); }
    try { chromeReceipt = await chrome?.close(); } catch (error) { ok = false; chromeReceipt = { error: String(error) }; }
    try { devLeftover = (await dev?.stop())?.leftoverPids ?? []; } catch (error) { ok = false; log.error(`${tag} dev server stop failed: ${error}`); }
    if (devLeftover.length > 0 || leftoverCount(chromeReceipt) > 0) ok = false;
    await writeFile(
      path.join(outDir, 'results.json'),
      JSON.stringify({ coverage, results, chromeReceipt, devLeftover }, null, 2),
    );
    log.info(`${tag} Evidence: ${outDir}`);
  }
  return { ok, results, chromeReceipt, devLeftover, outDir };
}

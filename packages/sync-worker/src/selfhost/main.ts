import process from 'node:process';
import { fileURLToPath } from 'node:url';
import { ConfigRefused, readSelfHostConfig } from './config.js';
import { openStore } from './wiring.js';
import { serve } from './server.js';

/**
 * Entry point of the self-hosted build: `node dist/selfhost/main.js`. Configuration comes from the environment
 * (README, "Self-hosted build"). It refuses to start on a bad configuration and prints no secret.
 */
async function main(): Promise<void> {
  const migrationsDir = fileURLToPath(new URL('../../migrations', import.meta.url));
  const cfg = readSelfHostConfig(process.env, migrationsDir);
  const store = await openStore({
    source: process.env,
    dataDir: cfg.dataDir,
    migrationsDir: cfg.migrationsDir,
    shardCount: cfg.shardCount,
    nowMs: Date.now(),
  });
  const running = await serve({
    env: store.env,
    host: cfg.host,
    port: cfg.port,
    publicOrigin: cfg.publicOrigin,
    compactEveryMs: cfg.compactEveryMs,
    ...(cfg.clientIpHeader === undefined ? {} : { clientIpHeader: cfg.clientIpHeader }),
  });
  console.log(JSON.stringify({ event: 'sync.selfhost.listening', host: cfg.host, port: running.port, shards: cfg.shardCount }));

  const stop = (): void => {
    void running.close().then(
      () => {
        store.close();
        process.exitCode = 0;
      },
      () => {
        store.close();
        process.exitCode = 1;
      },
    );
  };
  process.on('SIGINT', stop);
  process.on('SIGTERM', stop);
}

main().catch((e: unknown) => {
  if (e instanceof ConfigRefused) {
    console.error(`sync-selfhost refused to start: ${e.message}`);
  } else {
    console.error(`sync-selfhost failed to start: ${e instanceof Error ? e.name : 'unknown error'}`);
  }
  process.exitCode = 1;
});

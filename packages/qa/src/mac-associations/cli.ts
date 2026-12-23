#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { parseArgs, parseMatrixConfig, runMatrix, usage } from './index.js';

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  const args = parseArgs(argv);
  if (args.help) {
    console.log(usage());
    return;
  }
  // The config is typed data from a file: parsed and checked before any LaunchServices call.
  const config = parseMatrixConfig(JSON.parse(readFileSync(args.config!, 'utf8')));
  const result = await runMatrix(config, argv);
  console.log(typeof result === 'string' ? result : JSON.stringify(result));
}

main().catch((error: unknown) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
});

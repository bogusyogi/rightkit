#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { lookupOwnership, ownershipSessionDecision, renderSessionCatalog } from './ownership-session-hook.mjs';

if (process.argv[2] === '--catalog') {
  process.stdout.write(renderSessionCatalog() + '\n');
} else if (process.argv[2] === '--lookup') {
  const result = lookupOwnership(process.argv.slice(3).join(' '));
  if (!result) {
    process.stderr.write('Supply a matching capability or package. Use --catalog to list all entries.\n');
    process.exitCode = 1;
  } else process.stdout.write(result + '\n');
} else {
  let input = {};
  try { input = JSON.parse(readFileSync(0, 'utf8') || '{}'); } catch {  }
  process.stdout.write(JSON.stringify(ownershipSessionDecision(input)) + '\n');
}

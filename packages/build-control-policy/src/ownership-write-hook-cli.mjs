#!/usr/bin/env node
import { ownershipWriteDecision } from './ownership-write-hook.mjs';
let raw = ''; for await (const chunk of process.stdin) raw += chunk;
const decision = ownershipWriteDecision(JSON.parse(raw));
const { decision: verdict, ...wire } = decision;
process.stdout.write(`${JSON.stringify(verdict === 'allow' ? wire : decision)}\n`);
if (decision.hookSpecificOutput?.permissionDecision === 'deny') process.exitCode = 2;

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { codexHookCommand } from './install-agent-policy.mjs';

// Codex on Windows runs a hook through PowerShell, which rejects `"node" "hook.mjs"` (rk#798).
test('the Windows Codex hook command calls node through the PowerShell call operator', () => {
  assert.equal(
    codexHookCommand('C:\\Program Files\\nodejs\\node.exe', "D:\\it's here\\hook.mjs", 'win32'),
    "& 'C:\\Program Files\\nodejs\\node.exe' 'D:\\it''s here\\hook.mjs'",
  );
});

test('the Windows Codex hook command runs under powershell', { skip: process.platform !== 'win32' && 'PowerShell is the Windows Codex shell' }, (t) => {
  const directory = mkdtempSync(join(tmpdir(), "rk hook's "));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const script = join(directory, 'hook.mjs');
  writeFileSync(script, "process.stdout.write('hook-ran');\n");
  const result = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', codexHookCommand(process.execPath, script)], { encoding: 'utf8', windowsHide: true });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), 'hook-ran');
});

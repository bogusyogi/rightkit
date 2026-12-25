import assert from 'node:assert/strict';
import test from 'node:test';
import { heavyCommandViolation, heavyPathViolation, loadAppOwners } from './agent-heavy-write-guard.mjs';

const REPO = '/Volumes/D/claude/app';
const DIRECTORIES = new Set(['/', '/Users', '/Users/agent', '/Volumes', '/Volumes/D', '/Volumes/D/claude', REPO, `${REPO}/.git`, '/Volumes/D/scratch', '/Volumes/D/scratch/x']);
const fs = {
  kind: (target) => (DIRECTORIES.has(target) ? 'dir' : null),
  realpath: (target) => target,
  device: (target) => (target.startsWith('/Volumes/D') ? 2 : 1),
  readFile: () => { throw Object.assign(new Error('missing'), { code: 'ENOENT' }); },
};
const gitRunner = () => ({ status: 0, stdout: `${REPO}\n${REPO}/.git\n${REPO}/.git\n` });
const check = (command) => heavyCommandViolation(command, { fs, gitRunner, env: {}, home: '/Users/agent', cwd: REPO, owners: [] });

test('git apply of an absolute patch is accepted in a repository on the agent volume', () => {
  for (const command of [
    `git -C ${REPO} apply /Volumes/D/scratch/x/change.patch`,
    'git apply --check /Volumes/D/scratch/x/change.patch',
    `git -C ${REPO} apply --3way --whitespace=nowarn -p1 --directory=src /Volumes/D/scratch/x/change.patch`,
  ]) assert.equal(check(command), null, command);
});

test('git apply shapes that can leave the repository or cannot be resolved are refused', () => {
  for (const command of [
    `git -C ${REPO} apply --unsafe-paths /Volumes/D/scratch/x/change.patch`,
    `git -C ${REPO} apply --unsafe /Volumes/D/scratch/x/change.patch`,
    `git -C ${REPO} apply --directory=/Volumes/D/scratch/x /Volumes/D/scratch/x/change.patch`,
    `git -C ${REPO} apply --directory ../other /Volumes/D/scratch/x/change.patch`,
    `git -C ${REPO} apply --build-fake-ancestor=/Volumes/E/index /Volumes/D/scratch/x/change.patch`,
    `git -C ${REPO} apply change.patch`,
    `git -C ${REPO} apply /Volumes/D/scratch/x/*.patch`,
    `git -C ${REPO} apply $FLAGS /Volumes/D/scratch/x/change.patch`,
    `git -C ${REPO} apply`,
    'git -C /tmp/elsewhere apply /Volumes/D/scratch/x/change.patch',
  ]) assert.notEqual(check(command), null, command);
});

test('a literal assignment on the same line is used in a later redirect', () => {
  for (const command of [
    'D=/Volumes/D/scratch/x; echo note > "$D/n.md"',
    'D=/Volumes/D/scratch/x && echo note > "$D/n.md"',
  ]) assert.equal(check(command), null, command);
});

test('an ambiguous or off-volume value in a redirect is refused', () => {
  for (const command of [
    'D=/Volumes/D/scratch/x echo note > "$D/n.md"',
    'D=$(pwd); echo note > "$D/n.md"',
    'D=/Volumes/D/scratch/*; echo note > "$D/n.md"',
    'D=/Volumes/E/x; echo note > "$D/n.md"',
  ]) assert.notEqual(check(command), null, command);
});

test('a redirect that uses a variable assigned on another line is refused', () => {
  for (const command of [
    'D=/Volumes/D/scratch/x\necho note > "$D/n.md"',
    'D=/Volumes/D/scratch/x;\necho note > "${D}/n.md"',
    'D=/Volumes/D/scratch/x &&\necho note >> "$D/n.md"',
    'export D=/Volumes/D/scratch/x\n(echo note > "$D/n.md")',
    'D=/Volumes/D/scratch/x; (true\n); echo note > "$D/n.md"',
  ]) assert.notEqual(check(command), null, command);
  for (const command of [
    'cd /Volumes/D/scratch/x\nD=/Volumes/D/scratch/x; echo note > "$D/n.md"',
    'D=/Volumes/D/scratch/x\nD=/Volumes/D/scratch/x && echo note > "$D/n.md"',
  ]) assert.equal(check(command), null, command);
});

test('the Ward rename protects both old installed RightPass caches and the new repository cache name', () => {
  const owners = loadAppOwners();
  for (const owner of ['RightPass', 'com.orthiclabs.rightpass', 'Ward']) {
    const hit = heavyPathViolation(`/Users/agent/Library/Caches/${owner}/entry`, {
      fs, home: '/Users/agent', cwd: REPO, owners,
    });
    assert.equal(hit?.rule, 'internal-heavy-path', owner);
  }
});

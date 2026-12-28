import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { parseWranglerToml, WORKER_SOURCES } from '../scripts/build-dist.mjs';

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const PKG_DIR = resolve(TEST_DIR, '..');
const REPO_ROOT = resolve(PKG_DIR, '..', '..');
// A registry crate's source under any Cargo home but the /cargo that the build writes, or a home folder.
const LOCAL_PATH = /(?<!\/cargo)\/registry\/src\/|\/(?:Users|home|Volumes)\/[\w.-]+\//;

function walkFilesSorted(dir, prefix = '') {
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1));
  const out = [];
  for (const entry of entries) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkFilesSorted(full, rel));
    } else if (entry.isFile()) {
      out.push({ rel, full });
    }
  }
  return out;
}

test('packed tarball unpacks current dist/ and matches manifest.json hashes and wrangler*.toml', () => {
  const pkgJson = JSON.parse(readFileSync(join(PKG_DIR, 'package.json'), 'utf8'));
  assert.equal(pkgJson.rightkit?.packedBy, 'gate');
  const tmp = mkdtempSync(join(tmpdir(), 'rk-cf-workers-verify-'));

  try {
    // Always pack the current build's dist/ into tmp; never read a stale .tgz from GATE_TARGET_DIR.
    execFileSync('pnpm', ['pack', '--pack-destination', tmp], {
      cwd: PKG_DIR,
      stdio: 'pipe',
      shell: false,
    });
    const packed = readdirSync(tmp).filter((f) => f.endsWith('.tgz'));
    assert.equal(packed.length, 1, `expected one .tgz in ${tmp}, found ${packed.length}`);
    const tgzPath = join(tmp, packed[0]);

    const extractDir = join(tmp, 'unpacked');
    execFileSync('mkdir', ['-p', extractDir], { shell: false });
    execFileSync('tar', ['-xzf', tgzPath, '-C', extractDir], { shell: false });

    const distRoot = join(extractDir, 'package', 'dist');
    const manifestPath = join(distRoot, 'manifest.json');
    assert.ok(existsSync(manifestPath), 'unpacked tarball must include dist/manifest.json');

    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
    assert.equal(manifest.schema, 'rightkit-cloudflare-workers/1');
    assert.equal(manifest.name, '@rightkit/cloudflare-workers');
    assert.equal(manifest.version, pkgJson.version);

    for (const source of WORKER_SOURCES) {
      const entry = manifest.workers?.[source.key];
      assert.ok(entry, `manifest must declare worker "${source.key}"`);

      // Cross-check manifest metadata directly against the crate's wrangler*.toml.
      const wrangler = parseWranglerToml(readFileSync(join(REPO_ROOT, source.wranglerToml), 'utf8'));
      assert.equal(entry.main_module, wrangler.main_module);
      assert.equal(entry.compatibility_date, wrangler.compatibility_date);
      assert.deepEqual(entry.bindings.d1, wrangler.d1);
      assert.deepEqual(entry.bindings.r2, wrangler.r2);
      assert.deepEqual(entry.bindings.durable_objects, wrangler.durable_objects);
      assert.deepEqual(entry.bindings.vars, wrangler.vars);
      assert.deepEqual(entry.durable_object_migrations, wrangler.durable_object_migrations);
      assert.deepEqual(entry.crons, wrangler.crons);
      assert.deepEqual(entry.bindings.secrets, source.secrets);

      assert.ok(Array.isArray(entry.files) && entry.files.length >= 3, `worker "${source.key}" missing files`);
      const listed = new Map();
      for (const file of entry.files) {
        assert.match(file.sha256, /^[0-9a-f]{64}$/, `invalid sha256 for ${source.key}/${file.path}`);
        const full = join(distRoot, source.key, file.path);
        assert.ok(existsSync(full), `missing packed file ${source.key}/${file.path}`);
        const data = readFileSync(full);
        assert.equal(data.byteLength, file.bytes, `byte length mismatch for ${source.key}/${file.path}`);
        const actualSha = createHash('sha256').update(data).digest('hex');
        assert.equal(actualSha, file.sha256, `sha256 mismatch for ${source.key}/${file.path}`);
        listed.set(file.path, file.sha256);
        assert.doesNotMatch(data.toString('latin1'), LOCAL_PATH, `a folder of the building machine is in ${source.key}/${file.path}`);
      }

      for (const req of ['index.js', 'index_bg.js', 'index_bg.wasm']) {
        assert.ok(listed.has(req), `worker "${source.key}" must include ${req}`);
      }

      const actualFiles = walkFilesSorted(join(distRoot, source.key)).map((f) => f.rel);
      assert.deepEqual(
        actualFiles.sort(),
        [...listed.keys()].sort(),
        `unpacked files for "${source.key}" must match manifest.json exactly`,
      );
    }
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

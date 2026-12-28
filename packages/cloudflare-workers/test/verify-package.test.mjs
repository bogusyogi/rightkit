import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const PKG_DIR = resolve(TEST_DIR, '..');

function walkFilesSorted(dir, prefix = '') {
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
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

test('packed tarball unpacks cleanly and every dist file matches manifest.json SHA-256', () => {
  const pkgJson = JSON.parse(readFileSync(join(PKG_DIR, 'package.json'), 'utf8'));
  const tmp = mkdtempSync(join(tmpdir(), 'rk-cf-workers-verify-'));

  try {
    const gateTgz = process.env.GATE_TARGET_DIR
      ? join(resolve(process.env.GATE_TARGET_DIR), 'rightkit-cloudflare-workers.tgz')
      : '';
    let tgzPath = gateTgz && existsSync(gateTgz) ? gateTgz : '';

    if (!tgzPath) {
      // Tests may run before Gate's package stage; pack already-built dist/ into tmp with zero compilation.
      execFileSync('pnpm', ['pack', '--pack-destination', tmp], {
        cwd: PKG_DIR,
        stdio: 'pipe',
        shell: false,
      });
      const packed = readdirSync(tmp).filter((f) => f.endsWith('.tgz'));
      assert.equal(packed.length, 1, `expected one .tgz in ${tmp}, found ${packed.length}`);
      tgzPath = join(tmp, packed[0]);
    }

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

    for (const key of ['relay', 'signal', 'vault-sync']) {
      const entry = manifest.workers?.[key];
      assert.ok(entry, `manifest must declare worker "${key}"`);
      assert.equal(entry.main_module, 'index.js');
      assert.ok(entry.compatibility_date, `worker "${key}" missing compatibility_date`);
      assert.ok(Array.isArray(entry.files) && entry.files.length >= 3, `worker "${key}" missing files`);

      const listed = new Map();
      for (const file of entry.files) {
        assert.match(file.sha256, /^[0-9a-f]{64}$/, `invalid sha256 for ${key}/${file.path}`);
        const full = join(distRoot, key, file.path);
        assert.ok(existsSync(full), `missing packed file ${key}/${file.path}`);
        const data = readFileSync(full);
        assert.equal(data.byteLength, file.bytes, `byte length mismatch for ${key}/${file.path}`);
        const actualSha = createHash('sha256').update(data).digest('hex');
        assert.equal(actualSha, file.sha256, `sha256 mismatch for ${key}/${file.path}`);
        listed.set(file.path, file.sha256);
      }

      for (const req of ['index.js', 'index_bg.js', 'index_bg.wasm']) {
        assert.ok(listed.has(req), `worker "${key}" must include ${req}`);
      }

      const actualFiles = walkFilesSorted(join(distRoot, key)).map((f) => f.rel);
      assert.deepEqual(
        actualFiles,
        [...listed.keys()].sort(),
        `unpacked files for "${key}" must match manifest.json exactly`,
      );
    }
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

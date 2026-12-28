#!/usr/bin/env node
// Packages Gate-built Cloudflare Worker wasm binaries (relay, signal, vault-sync) into
// packages/cloudflare-workers/dist/<worker>/ and writes dist/manifest.json with pinned SHA-256 hashes.
// Reads compatibility_date, bindings, Durable Object classes/migrations, and crons directly from each
// crate's wrangler*.toml so settings are never typed twice.
// Invoked only by RightKit Gate ([workspace.cloudflare-workers]); never runs cargo or wrangler.

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { parse } from 'smol-toml';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const PKG_DIR = resolve(SCRIPT_DIR, '..');
const REPO_ROOT = resolve(PKG_DIR, '..', '..');
const PACKAGER = join(REPO_ROOT, 'crates', 'rightkit-vault-sync-worker', 'scripts', 'package-worker.mjs');
const DIST_DIR = join(PKG_DIR, 'dist');

export const WORKER_SOURCES = [
  {
    key: 'relay',
    crate: 'rightkit-relay-worker',
    wasmFile: 'rightkit_relay_worker.wasm',
    wranglerToml: 'crates/rightkit-relay-worker/wrangler.toml',
    secrets: [],
  },
  {
    key: 'signal',
    crate: 'rightkit-signal-worker',
    wasmFile: 'rightkit_signal_worker.wasm',
    wranglerToml: 'crates/rightkit-signal-worker/wrangler.toml',
    secrets: [
      { name: 'TURN_KEY_ID', required: true, note: 'Cloudflare Realtime TURN key UID' },
      { name: 'TURN_KEY_API_TOKEN', required: true, note: 'Cloudflare Realtime TURN API token' },
    ],
  },
  {
    key: 'vault-sync',
    crate: 'rightkit-vault-sync-worker',
    wasmFile: 'rightkit_vault_sync_worker.wasm',
    wranglerToml: 'crates/rightkit-vault-sync-worker/wrangler.single-owner.toml',
    secrets: [
      {
        name: 'ENROLMENT_CLAIM_SECRET',
        required: false,
        note: 'Required for secret-based POST /v2/owner/claim; optional when OWNER_ROOT_SIGN_KEY var is set for public-key claim (503 if neither is configured)',
      },
      {
        name: 'SYNC_JWT_SECRET',
        required: false,
        note: 'Optional in single-owner mode: generated and persisted in D1 on first start when unset',
      },
      {
        name: 'SYNC_JWT_SECRET_PREVIOUS',
        required: false,
        note: 'Optional previous signing key retained temporarily during JWT secret rotation',
      },
    ],
  },
];

const only = (value, keys) => Object.fromEntries(keys.filter((key) => value[key] !== undefined).map((key) => [key, value[key]]));

/** The fields of a wrangler.toml that a deployment of the Worker needs. */
export function parseWranglerToml(text) {
  const doc = parse(text);
  if (!doc.compatibility_date) {
    throw new Error('wrangler.toml missing compatibility_date');
  }
  return {
    main_module: (doc.main ?? 'build/index.js').replace(/^build\//, ''),
    compatibility_date: doc.compatibility_date,
    d1: (doc.d1_databases ?? []).map((d1) => only(d1, ['binding'])),
    r2: (doc.r2_buckets ?? []).map((r2) => only(r2, ['binding'])),
    durable_objects: (doc.durable_objects?.bindings ?? []).map((object) => ({ binding: object.name, class_name: object.class_name })),
    // Whole, so that a rename or a transfer of a class is never left out.
    durable_object_migrations: (doc.migrations ?? []).map((migration) => ({ ...migration })),
    vars: Object.keys(doc.vars ?? {}),
    crons: doc.triggers?.crons ?? [],
  };
}

function parseTargetDir(argv) {
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--target-dir' && argv[i + 1]) {
      return resolve(argv[i + 1]);
    }
  }
  if (process.env.GATE_TARGET_DIR) {
    return resolve(process.env.GATE_TARGET_DIR);
  }
  throw new Error('missing --target-dir or GATE_TARGET_DIR');
}

function readCrateVersion(crateName) {
  const toml = readFileSync(join(REPO_ROOT, 'crates', crateName, 'Cargo.toml'), 'utf8');
  const m = /^\s*version\s*=\s*"([^"]+)"/m.exec(toml);
  if (!m) {
    throw new Error(`cannot read version from crates/${crateName}/Cargo.toml`);
  }
  return m[1];
}

function contentTypeFor(relPath) {
  if (relPath.endsWith('.wasm')) return 'application/wasm';
  if (relPath.endsWith('.js') || relPath.endsWith('.mjs')) return 'application/javascript+module';
  if (relPath.endsWith('.json')) return 'application/json';
  return 'application/octet-stream';
}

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

export function main(argv = process.argv.slice(2)) {
  const targetDir = parseTargetDir(argv);
  const wasmReleaseDir = join(targetDir, 'wasm32-unknown-unknown', 'release');
  const pkgJson = JSON.parse(readFileSync(join(PKG_DIR, 'package.json'), 'utf8'));

  rmSync(DIST_DIR, { recursive: true, force: true });
  mkdirSync(DIST_DIR, { recursive: true });

  const manifestWorkers = {};
  for (const spec of WORKER_SOURCES) {
    const wasmPath = join(wasmReleaseDir, spec.wasmFile);
    if (!existsSync(wasmPath)) {
      throw new Error(`Gate-built wasm artifact not found: ${wasmPath}`);
    }
    const wrangler = parseWranglerToml(readFileSync(join(REPO_ROOT, spec.wranglerToml), 'utf8'));
    const outDir = join(DIST_DIR, spec.key);
    execFileSync(
      process.execPath,
      [PACKAGER, '--wasm', wasmPath, '--out', outDir],
      { stdio: 'inherit', shell: false },
    );

    rmSync(join(outDir, 'package.json'), { force: true });

    const files = [];
    for (const { rel, full } of walkFilesSorted(outDir)) {
      const data = readFileSync(full);
      files.push({
        path: rel,
        content_type: contentTypeFor(rel),
        bytes: data.byteLength,
        sha256: createHash('sha256').update(data).digest('hex'),
      });
    }

    manifestWorkers[spec.key] = {
      crate: spec.crate,
      crate_version: readCrateVersion(spec.crate),
      main_module: wrangler.main_module,
      compatibility_date: wrangler.compatibility_date,
      bindings: {
        d1: wrangler.d1,
        r2: wrangler.r2,
        durable_objects: wrangler.durable_objects,
        vars: wrangler.vars,
        secrets: spec.secrets,
      },
      durable_object_migrations: wrangler.durable_object_migrations,
      crons: wrangler.crons,
      files,
    };
  }

  const manifest = {
    schema: 'rightkit-cloudflare-workers/1',
    name: pkgJson.name,
    version: pkgJson.version,
    ...(process.env.GATE_COMMIT ? { source_commit: process.env.GATE_COMMIT } : {}),
    workers: manifestWorkers,
  };

  writeFileSync(join(DIST_DIR, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(`wrote ${join(DIST_DIR, 'manifest.json')} (${Object.keys(manifestWorkers).length} workers)`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main();
}

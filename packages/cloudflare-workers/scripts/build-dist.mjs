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

function stripComment(line) {
  let inQuotes = false;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (ch === '\\' && inQuotes) {
      escaped = true;
      continue;
    }
    if (ch === '"') {
      inQuotes = !inQuotes;
      continue;
    }
    if (ch === '#' && !inQuotes) {
      return line.slice(0, i);
    }
  }
  return line;
}

function parseTomlValue(raw) {
  const s = raw.trim();
  if (s.startsWith('"') && s.endsWith('"')) {
    return JSON.parse(s);
  }
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (/^-?\d+$/.test(s)) return Number(s);
  if (s.startsWith('[') && s.endsWith(']')) {
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    return JSON.parse(s);
  }
  throw new Error(`unsupported TOML value: ${s}`);
}

/**
 * Parse the wrangler.toml fields needed for the Worker deployment manifest directly from source.
 */
export function parseWranglerToml(text) {
  const doc = {
    main_module: 'index.js',
    compatibility_date: '',
    d1: [],
    r2: [],
    durable_objects: [],
    durable_object_migrations: [],
    vars: [],
    crons: [],
  };

  let section = '';
  let currentItem = null;

  const flushItem = () => {
    if (!currentItem) return;
    if (section === 'd1_databases') {
      if (currentItem.binding) doc.d1.push({ binding: currentItem.binding });
    } else if (section === 'r2_buckets') {
      if (currentItem.binding) doc.r2.push({ binding: currentItem.binding });
    } else if (section === 'durable_objects.bindings') {
      if (currentItem.name && currentItem.class_name) {
        doc.durable_objects.push({ binding: currentItem.name, class_name: currentItem.class_name });
      }
    } else if (section === 'migrations') {
      if (currentItem.tag) {
        const mig = { tag: currentItem.tag };
        if (Array.isArray(currentItem.new_sqlite_classes) && currentItem.new_sqlite_classes.length > 0) {
          mig.new_sqlite_classes = currentItem.new_sqlite_classes;
        }
        if (Array.isArray(currentItem.new_classes) && currentItem.new_classes.length > 0) {
          mig.new_classes = currentItem.new_classes;
        }
        if (Array.isArray(currentItem.deleted_classes) && currentItem.deleted_classes.length > 0) {
          mig.deleted_classes = currentItem.deleted_classes;
        }
        doc.durable_object_migrations.push(mig);
      }
    }
    currentItem = null;
  };

  for (const rawLine of text.split(/\r?\n/)) {
    const line = stripComment(rawLine).trim();
    if (!line) continue;

    const arrTable = /^\[\[([^\]]+)\]\]$/.exec(line);
    if (arrTable) {
      flushItem();
      section = arrTable[1].trim();
      currentItem = {};
      continue;
    }

    const table = /^\[([^\]]+)\]$/.exec(line);
    if (table) {
      flushItem();
      section = table[1].trim();
      continue;
    }

    const eqIdx = line.indexOf('=');
    if (eqIdx === -1) continue;
    const key = line.slice(0, eqIdx).trim();
    const val = parseTomlValue(line.slice(eqIdx + 1));

    if (currentItem) {
      currentItem[key] = val;
    } else if (section === '') {
      if (key === 'compatibility_date') doc.compatibility_date = String(val);
      if (key === 'main') {
        const mainStr = String(val);
        doc.main_module = mainStr.startsWith('build/') ? mainStr.slice('build/'.length) : mainStr;
      }
    } else if (section === 'triggers') {
      if (key === 'crons' && Array.isArray(val)) doc.crons = val.map(String);
    } else if (section === 'vars') {
      doc.vars.push(key);
    }
  }
  flushItem();

  if (!doc.compatibility_date) {
    throw new Error('wrangler.toml missing compatibility_date');
  }
  return doc;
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

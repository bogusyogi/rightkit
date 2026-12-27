#!/usr/bin/env node
// Reusable Cloudflare Workers packager for Gate-built Rust wasm32-unknown-unknown binaries (`worker` 0.10.x).
// Takes a Gate-built `.wasm` artifact, runs pinned `wasm-bindgen`, emits the `worker-build 0.10` ESM
// `WorkerEntrypoint` shim (`index.js` + `index_bg.js` + `index_bg.wasm` + `worker/shim.mjs`), and reports
// exact raw and gzipped bundle sizes (verifying the Cloudflare Free Plan 3 MiB compressed cap).
//
// Usage:
//   node package-worker.mjs --wasm <path/to/crate.wasm> --out <out-dir> [--wasm-bindgen <bin>] [--expected-version 0.2.131]
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { gzipSync } from 'node:zlib';

export const DEFAULT_WASM_BINDGEN_VERSION = '0.2.131';
export const CF_FREE_PLAN_GZIP_LIMIT_BYTES = 3 * 1024 * 1024;

export function parseArgs(argv) {
  const flags = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (!arg.startsWith('--')) continue;
    const key = arg.slice(2);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith('--')) {
      flags[key] = true;
    } else {
      flags[key] = next;
      i++;
    }
  }
  return flags;
}

function exportDecls(content) {
  const decls = [];
  let idx = 0;
  while ((idx = content.indexOf('export ', idx)) !== -1) {
    const prev = idx === 0 ? '\n' : content[idx - 1];
    if (/\s|[;}]/.test(prev)) {
      decls.push(content.slice(idx));
    }
    idx += 7;
  }
  return decls;
}

export function generateShim(indexJsContent) {
  const funcNames = [];
  const classNames = [];
  for (const decl of exportDecls(indexJsContent)) {
    const fnMatch = /^export\s+(?:async\s+)?function\s+([A-Za-z0-9_$]+)\s*\(/.exec(decl);
    if (fnMatch) {
      funcNames.push(fnMatch[1]);
      continue;
    }
    const asMatch = /^export\s*\{([^}]*)\}/.exec(decl);
    if (asMatch) {
      for (const spec of asMatch[1].split(',')) {
        const trimmed = spec.trim();
        if (!trimmed) continue;
        const renamed = /\bas\s+([A-Za-z0-9_$]+)$/.exec(trimmed);
        if (renamed) {
          funcNames.push(renamed[1]);
        } else if (/^[A-Za-z0-9_$]+$/.test(trimmed)) {
          funcNames.push(trimmed);
        }
      }
      continue;
    }
    const clsMatch = /^export\s+class\s+([A-Za-z0-9_$]+)\b/.exec(decl);
    if (clsMatch) {
      classNames.push(clsMatch[1]);
    }
  }

  const hasTcp = funcNames.includes('connect');
  const hasUdp = funcNames.includes('connect_udp');
  const handlers = [];
  for (const name of funcNames) {
    if (name === 'connect' || name === 'connect_udp') continue;
    if (name === 'fetch' || name === 'queue' || name === 'scheduled' || name === 'email') {
      handlers.push(
        `Entrypoint.prototype.${name} = function ${name} (arg) {\n  return exports.${name}.call(this, arg, this.env, this.ctx);\n}`,
      );
    } else {
      handlers.push(`Entrypoint.prototype.${name} = exports.${name};`);
    }
  }
  if (hasTcp || hasUdp) {
    handlers.push(
      `Entrypoint.prototype.connect = function connect (arg) {\n` +
        `  if (arg.protocol === "udp") {\n` +
        (hasUdp
          ? `    return exports.connect_udp.call(this, arg, this.env, this.ctx);\n`
          : `    throw new TypeError("No UDP connect handler is defined");\n`) +
        `  } else {\n` +
        (hasTcp
          ? `    return exports.connect.call(this, arg, this.env, this.ctx);\n`
          : `    throw new TypeError("No TCP connect handler is defined");\n`) +
        `  }\n}`,
    );
  }

  const lines = [
    'import { WorkerEntrypoint } from "cloudflare:workers";',
    'import * as exports from "./index_bg.js";',
    '',
    'class Entrypoint extends WorkerEntrypoint {}',
    '',
    ...handlers,
    '',
    'export default Entrypoint;',
  ];
  for (const cls of classNames) {
    lines.push(`export const ${cls} = exports.${cls};`);
  }
  lines.push('');
  return lines.join('\n');
}

function walkFiles(dir, prefix = '') {
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkFiles(full, rel));
    } else if (entry.isFile()) {
      out.push({ rel, full });
    }
  }
  return out;
}

export function main(argv = process.argv.slice(2)) {
  const flags = parseArgs(argv);
  const wasmPath = flags.wasm ? resolve(String(flags.wasm)) : '';
  const outDir = flags.out ? resolve(String(flags.out)) : '';
  const wasmBindgenBin = String(flags['wasm-bindgen'] ?? 'wasm-bindgen');
  const expectedVersion = String(flags['expected-version'] ?? DEFAULT_WASM_BINDGEN_VERSION);

  if (!wasmPath || !outDir) {
    throw new Error(
      'usage: node package-worker.mjs --wasm <crate.wasm> --out <out-dir> [--wasm-bindgen <bin>] [--expected-version 0.2.131]',
    );
  }
  if (!existsSync(wasmPath)) {
    throw new Error(`Gate-built wasm not found: ${wasmPath}`);
  }

  const versionOut = execFileSync(wasmBindgenBin, ['--version'], { encoding: 'utf8', shell: false }).trim();
  const actualVersion = versionOut.split(/\s+/)[1];
  if (actualVersion !== expectedVersion) {
    throw new Error(`wasm-bindgen version mismatch: got ${actualVersion}, expected ${expectedVersion}`);
  }

  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });

  execFileSync(
    wasmBindgenBin,
    [
      '--target',
      'module',
      '--out-name',
      'index',
      '--no-typescript',
      '--force-enable-abort-handler',
      '--out-dir',
      outDir,
      wasmPath,
    ],
    { stdio: 'inherit', shell: false },
  );

  const generatedIndex = join(outDir, 'index.js');
  const bgJs = join(outDir, 'index_bg.js');
  const bgWasm = join(outDir, 'index_bg.wasm');
  if (!existsSync(generatedIndex) || !existsSync(bgWasm)) {
    throw new Error(`wasm-bindgen did not emit index.js and index_bg.wasm in ${outDir}`);
  }

  const indexContent = readFileSync(generatedIndex, 'utf8');
  const shim = generateShim(indexContent);
  renameSync(generatedIndex, bgJs);
  writeFileSync(generatedIndex, shim);

  mkdirSync(join(outDir, 'worker'), { recursive: true });
  writeFileSync(
    join(outDir, 'worker', 'shim.mjs'),
    '// Backwards-compat wrapper alias matching worker-build 0.10.\nexport * from "../index.js";\nexport { default } from "../index.js";\n',
  );
  writeFileSync(
    join(outDir, 'package.json'),
    `${JSON.stringify(
      {
        type: 'module',
        main: 'index.js',
        files: ['index_bg.wasm', 'index.js', 'index_bg.js', 'snippets', 'worker/shim.mjs'],
        sideEffects: ['./index.js', './index_bg.js', './snippets/*'],
      },
      null,
      2,
    )}\n`,
  );

  let totalRaw = 0;
  let totalGzip = 0;
  const files = [];
  for (const { rel, full } of walkFiles(outDir)) {
    if (rel === 'package.json') continue;
    const data = readFileSync(full);
    const gz = gzipSync(data, { level: 9 });
    totalRaw += data.byteLength;
    totalGzip += gz.byteLength;
    files.push({
      file: rel,
      rawBytes: data.byteLength,
      gzipBytes: gz.byteLength,
      sha256: createHash('sha256').update(data).digest('hex'),
    });
  }

  const summary = {
    wasmBindgen: actualVersion,
    inputWasmBytes: statSync(wasmPath).size,
    outDir,
    totalRawBytes: totalRaw,
    totalGzipBytes: totalGzip,
    cfFreePlanLimitBytes: CF_FREE_PLAN_GZIP_LIMIT_BYTES,
    fitsCfFreePlan: totalGzip < CF_FREE_PLAN_GZIP_LIMIT_BYTES,
    files,
  };
  console.log(JSON.stringify(summary, null, 2));
  if (!summary.fitsCfFreePlan) {
    throw new Error(
      `bundle exceeds Cloudflare Free Plan 3 MiB gzip limit (${totalGzip} > ${CF_FREE_PLAN_GZIP_LIMIT_BYTES})`,
    );
  }
  return summary;
}

const isEntrypoint = Boolean(process.argv[1]) && import.meta.url === pathToFileURL(resolve(process.argv[1])).href;
if (isEntrypoint) {
  main();
}

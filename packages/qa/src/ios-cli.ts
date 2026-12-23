#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { readFileSync, realpathSync, statSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import { parseArgs } from 'node:util';
import { buildShortcut, type ShortcutSpec } from './ios-shortcut-build.js';
import { runShortcutE2e, type ShortcutE2eConfig } from './ios-shortcut-e2e.js';
import { summarizeTrace, type TraceSummaryConfig } from './ios-trace-summary.js';

const USAGE = `rightkit-qa-ios <command> --config <file>

  shortcut-e2e --device <id> --output <new dir> [--cold] [--entry shortcut-url|action-button] [--native-driver <file>] [--duration <2-15>]
  trace-summary <trace.jsonl> [--after-event-index <n>] [--max-age-minutes <n>] [--max-transcription-total-ms <n>]
                [--min-transcription-chars <n>] [--require-local-model-engine] [--require <surface>]... [--report-md <file>]
  shortcut-build [--output <file>]

The config file holds the app's values: shortcutE2e, traceSummary and shortcut { output, ...spec }.`;

class UsageError extends Error {}

function number(value: string | undefined, flag: string, integer = false): number | undefined {
  if (value === undefined) return undefined;
  const parsed = Number(value);
  if (!value.trim() || !Number.isFinite(parsed) || (integer && !Number.isInteger(parsed))) throw new UsageError(`${flag} must be ${integer ? 'an integer' : 'a number'}`);
  return parsed;
}

function insideRepository(folder: string, declared: string): string {
  const top = spawnSync('git', ['-C', folder, 'rev-parse', '--show-toplevel'], { encoding: 'utf8', windowsHide: true });
  if (top.error || top.status !== 0) throw new UsageError('the config must be in a git repository');
  const output = resolve(folder, declared);
  const fromTop = relative(realpathSync(top.stdout.trim()), resolve(realpathSync(folder), declared));
  if (fromTop.split(sep)[0] === '..' || isAbsolute(fromTop)) throw new UsageError(`shortcut.output ${declared} leaves the git repository`);
  return output;
}

async function main(argv: string[]): Promise<number> {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      help: { type: 'boolean', short: 'h' },
      config: { type: 'string' },
      device: { type: 'string' },
      output: { type: 'string' },
      cold: { type: 'boolean' },
      entry: { type: 'string' },
      'native-driver': { type: 'string' },
      duration: { type: 'string' },
      'after-event-index': { type: 'string' },
      'max-age-minutes': { type: 'string' },
      'max-transcription-total-ms': { type: 'string' },
      'min-transcription-chars': { type: 'string' },
      'require-local-model-engine': { type: 'boolean' },
      require: { type: 'string', multiple: true },
      'report-md': { type: 'string' },
    },
  });
  if (values.help) {
    console.log(USAGE);
    return 0;
  }
  const [command, trace] = positionals;
  if (!values.config) throw new UsageError('--config is required');
  const config = JSON.parse(readFileSync(values.config, 'utf8'));
  const section = <T>(name: string): T => {
    if (!config[name]) throw new UsageError(`${values.config} has no ${name} section`);
    return config[name] as T;
  };

  if (command === 'shortcut-e2e') {
    const { device, output, entry = 'shortcut-url' } = values;
    const nativeDriver = values['native-driver'];
    const duration = number(values.duration, '--duration') ?? 4;
    if (!device || !output) throw new UsageError('--device and --output are required');
    if (entry !== 'shortcut-url' && entry !== 'action-button') throw new UsageError('--entry must be shortcut-url or action-button');
    if (duration < 2 || duration > 15) throw new UsageError('Capture duration must be 2–15 seconds');
    if (entry === 'action-button' && !(nativeDriver && statSync(nativeDriver, { throwIfNoEntry: false })?.isFile())) {
      throw new UsageError('Action Button requires existing authenticated --native-driver');
    }
    const receipt = await runShortcutE2e(section<ShortcutE2eConfig>('shortcutE2e'), { device, output, cold: values.cold, entry, nativeDriver, duration });
    return receipt.status === 'PASS' ? 0 : 1;
  }
  if (command === 'trace-summary') {
    if (!trace) throw new UsageError('trace-summary needs a trace file');
    return summarizeTrace(trace, section<TraceSummaryConfig>('traceSummary'), {
      afterEventIndex: number(values['after-event-index'], '--after-event-index', true),
      maxAgeMinutes: number(values['max-age-minutes'], '--max-age-minutes'),
      maxTranscriptionTotalMs: number(values['max-transcription-total-ms'], '--max-transcription-total-ms', true),
      minTranscriptionChars: number(values['min-transcription-chars'], '--min-transcription-chars', true),
      requireLocalModelEngine: values['require-local-model-engine'],
      require: values.require,
      reportMd: values['report-md'],
    });
  }
  if (command === 'shortcut-build') {
    const { output: declared, ...spec } = section<ShortcutSpec & { output: string }>('shortcut');
    const output = values.output ?? insideRepository(dirname(resolve(values.config)), declared);
    buildShortcut(spec, output);
    console.log(output);
    return 0;
  }
  throw new UsageError(`unknown command: ${command ?? '(none)'}`);
}

main(process.argv.slice(2)).then(
  (code) => {
    process.exitCode = code;
  },
  (error: NodeJS.ErrnoException) => {
    const usage = error instanceof UsageError || error.code?.startsWith('ERR_PARSE_ARGS');
    console.error(usage ? `${error.message}\n\n${USAGE}` : error.message);
    process.exitCode = usage ? 2 : 1;
  },
);

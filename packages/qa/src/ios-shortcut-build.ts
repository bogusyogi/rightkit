// Builds and signs an Apple Shortcut from a declarative description of an app's intents (macOS).
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

/** The output of an earlier action: its name and that action's id. */
export interface ShortcutOutput {
  output: string;
  of: string;
}

export type ShortcutAction =
  | { intent: string; id: string; parameters?: Record<string, ShortcutOutput> }
  | { copyToClipboard: ShortcutOutput; id: string }
  | { ifHasValue: ShortcutOutput; group: string; endId: string; then: ShortcutAction[] };

export interface ShortcutSpec {
  name: string;
  appName: string;
  bundleId: string;
  teamId: string;
  clientVersion: string;
  minimumClientVersion: number;
  icon: { glyph: number; startColor: number };
  types: string[];
  actions: ShortcutAction[];
}

type PlistValue = string | number | boolean | PlistValue[] | { [key: string]: PlistValue };

const attachment = ({ output, of }: ShortcutOutput) => ({
  Value: { OutputName: output, OutputUUID: of, Type: 'ActionOutput' },
  WFSerializationType: 'WFTextTokenAttachment',
});

// App Intent String parameters need text with embedded attachments: a bare attachment imports as an empty field.
const textParameter = (output: ShortcutOutput) => ({
  Value: { string: '\ufffc', attachmentsByRange: { '{0, 1}': attachment(output).Value } },
  WFSerializationType: 'WFTextTokenString',
});

function actionsFor(spec: ShortcutSpec, actions: ShortcutAction[]): PlistValue[] {
  return actions.flatMap((action): PlistValue[] => {
    if ('ifHasValue' in action) {
      const conditional = (parameters: Record<string, PlistValue>): PlistValue => ({
        WFWorkflowActionIdentifier: 'is.workflow.actions.conditional',
        WFWorkflowActionParameters: { GroupingIdentifier: action.group, ...parameters },
      });
      return [
        conditional({ WFCondition: 100, WFControlFlowMode: 0, WFInput: { Type: 'Variable', Variable: attachment(action.ifHasValue) } }),
        ...actionsFor(spec, action.then),
        conditional({ UUID: action.endId, WFControlFlowMode: 2 }),
      ];
    }
    if ('copyToClipboard' in action) {
      return [{
        WFWorkflowActionIdentifier: 'is.workflow.actions.setclipboard',
        WFWorkflowActionParameters: { UUID: action.id, WFInput: attachment(action.copyToClipboard) },
      }];
    }
    return [{
      WFWorkflowActionIdentifier: `${spec.bundleId}.${action.intent}`,
      WFWorkflowActionParameters: {
        AppIntentDescriptor: { AppIntentIdentifier: action.intent, BundleIdentifier: spec.bundleId, Name: spec.appName, TeamIdentifier: spec.teamId },
        OpenWhenRun: false,
        UUID: action.id,
        ...Object.fromEntries(Object.entries(action.parameters ?? {}).map(([name, output]) => [name, textParameter(output)])),
      },
    }];
  });
}

export function shortcutWorkflow(spec: ShortcutSpec): Record<string, PlistValue> {
  return {
    WFQuickActionSurfaces: [],
    WFWorkflowActions: actionsFor(spec, spec.actions),
    WFWorkflowAssociatedAppBundleIdentifier: spec.bundleId,
    WFWorkflowClientVersion: spec.clientVersion,
    WFWorkflowHasOutputFallback: false,
    WFWorkflowHasShortcutInputVariables: false,
    WFWorkflowIcon: { WFWorkflowIconGlyphNumber: spec.icon.glyph, WFWorkflowIconStartColor: spec.icon.startColor },
    WFWorkflowImportQuestions: [],
    WFWorkflowInputContentItemClasses: [],
    WFWorkflowMinimumClientVersion: spec.minimumClientVersion,
    WFWorkflowMinimumClientVersionString: String(spec.minimumClientVersion),
    WFWorkflowName: spec.name,
    WFWorkflowOutputContentItemClasses: [],
    WFWorkflowTypes: spec.types,
  };
}

const escapeXml = (value: string) => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

function plistNode(value: PlistValue): string {
  if (typeof value === 'string') return `<string>${escapeXml(value)}</string>`;
  if (typeof value === 'number') return `<integer>${value}</integer>`;
  if (typeof value === 'boolean') return value ? '<true/>' : '<false/>';
  if (Array.isArray(value)) return `<array>${value.map(plistNode).join('')}</array>`;
  return `<dict>${Object.entries(value).map(([key, item]) => `<key>${escapeXml(key)}</key>${plistNode(item)}`).join('')}</dict>`;
}

export function plistXml(value: PlistValue): string {
  return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0">${plistNode(value)}</plist>\n`;
}

export function buildShortcut(spec: ShortcutSpec, output: string): void {
  mkdirSync(dirname(output), { recursive: true });
  const temp = mkdtempSync('/tmp/rightkit-shortcut-');
  try {
    const unsigned = join(temp, `${spec.name}.wflow`);
    const signed = join(temp, `${spec.name}.shortcut`);
    writeFileSync(unsigned, plistXml(shortcutWorkflow(spec)), 'utf8');
    for (const [command, args] of [
      ['/usr/bin/plutil', ['-convert', 'binary1', unsigned]],
      ['/usr/bin/shortcuts', ['sign', '--mode', 'anyone', '--input', unsigned, '--output', signed]],
    ] as const) {
      const result = spawnSync(command, args, { stdio: 'inherit' });
      if (result.error) throw result.error;
      if (result.status !== 0) throw new Error(`${command} exited with ${result.status}`);
    }
    writeFileSync(output, readFileSync(signed));
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

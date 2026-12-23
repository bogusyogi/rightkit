export interface SettingsGeneratorConfig {
  root: string;
  /** The command named when a generated file is out of date. */
  command: string;
  manifest: string;
  sections: string[];
  swift: string;
  nameList: { source: string; constName: string; enumName: string; swift: string };
  rust: { path: string; sources: string };
  typescript: string;
  docs: { path: string; intro: string; anchor?: string; sectionColumn?: string };
  ownerKeys: { source: string; keys: string; prefixes: string };
}
export function generateSettings(
  config: SettingsGeneratorConfig,
  options?: { check?: boolean; log?: (line: string) => void; error?: (line: string) => void },
): number;
export function parseManifest(text: string, name?: string): Array<Record<string, unknown>>;
export function validate(items: Array<Record<string, unknown>>, sections: string[], name?: string): void;

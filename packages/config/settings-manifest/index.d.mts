export interface SettingsGeneratorConfig {
  root: string;
  /** The command named when a generated file is out of date. */
  command: string;
  manifest: string;
  sections: string[];
  swift: string;
  /** A second Swift file holding the manifest as a `SettingsSpec`, for a screen that draws the settings. */
  hubSwift?: { path: string; enumName: string };
  nameList: { source: string; constName: string; enumName: string; swift: string };
  rust: { path: string; sources: string };
  typescript: string;
  docs: { path: string; intro: string; anchor?: string; sectionColumn?: string };
  /** The lists the manifest's owner-only flags must match: the host's own, or RightKit's remote tools list. */
  ownerKeys: "remote-gateway" | { source: string; keys: string; prefixes: string };
}
export function generateSettings(
  config: SettingsGeneratorConfig,
  options?: { check?: boolean; log?: (line: string) => void; error?: (line: string) => void },
): number;
export function hubSwiftFile(
  items: Array<Record<string, unknown>>,
  hubSwift: { path: string; enumName: string },
  names: { command: string; manifest: string },
): string;
export function parseManifest(text: string, name?: string): Array<Record<string, unknown>>;
export function validate(items: Array<Record<string, unknown>>, sections: string[], name?: string): void;

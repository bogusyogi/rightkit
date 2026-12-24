export interface NativeCatalogConfig {
  root: string;
  /** The Xcode string catalog. */
  mac: string;
  /** The program's own JSON: `fromMac`, `overrides` and `strings`. */
  own: string;
  /** The source file holding the table. */
  target: string;
  /** The name of the table constant. */
  table: string;
  /** The translations each row holds, in order. */
  languages: readonly string[];
  /** How the program's author regenerates the table, named when a check fails. */
  command: string;
  /** Starts the lines the generator prints. */
  label: string;
}

export function catalogEntries(input: {
  mac: Record<string, unknown>;
  own: { fromMac: string[]; overrides: Record<string, Record<string, string>>; strings: Record<string, Record<string, string>> };
  languages: readonly string[];
  macName?: string;
  ownName?: string;
}): [string, string[]][];

export function generateNativeCatalog(
  config: NativeCatalogConfig,
  options?: { check?: boolean; log?: (line: string) => void; error?: (line: string) => void },
): number;

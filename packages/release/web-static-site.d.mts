export interface HeaderRules {
  comment: string;
  rules: Array<{ path: string; headers: Record<string, string> }>;
}
export interface StaticSiteOptions {
  app: string;
  version: string;
  commit: string;
  inputs?: Record<string, string | number | boolean | null>;
  csp: string;
  headers: HeaderRules;
}
export function headersFile(headers: HeaderRules): string;
export function sealStaticBundle(
  bundle: Record<string, any>,
  options: StaticSiteOptions,
): Array<{ fileName: string; source: string }>;
/** A Vite plugin. The type comes from the caller's `plugins` array, so this package does not depend on Vite. */
export function staticSitePlugin<Plugin = any>(options: StaticSiteOptions): Plugin;

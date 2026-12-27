export interface ContentSecurityPolicyInput {
  directives: Record<string, string>;
  headerOnly?: Record<string, string>;
  development?: { prepend?: Record<string, string>; omit?: string[] };
}
export function contentSecurityPolicies(input: ContentSecurityPolicyInput): {
  meta: string;
  header: string;
  development: string;
};
export function strictStaticPolicy(input: {
  connect?: string[];
  devConnect?: string;
  allowSelf?: string[];
  trustedTypes?: string[];
  comment: string;
}): {
  policies: { meta: string; header: string; development: string };
  headers: { comment: string; rules: Array<{ path: string; headers: Record<string, string> }> };
};
/** A Vite plugin. The type comes from the caller's `plugins` array, so this package does not depend on Vite. */
export function cspPlugin<Plugin = any>(policies: { meta: string; development: string }): Plugin;

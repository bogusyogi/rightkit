const NAME = /^[a-z][a-z-]*$/;
const POLICY = /^[a-z][a-z0-9-]*$/;
// `;` would start another directive, `"`, `<` and `>` would leave the meta attribute, a line break would leave the header.
const UNSAFE = /[;"<>\r\n]/;
const fail = (m) => { throw new Error(`csp: ${m}`); };
const entriesOf = (map, label) => Object.entries(map).map(([k, v]) => {
  if (!NAME.test(k)) fail(`${label} has a bad directive name ${JSON.stringify(k)}`);
  if (typeof v !== "string" || UNSAFE.test(v)) fail(`${label} ${k} has a bad value ${JSON.stringify(v)}`);
  return [k, v];
});
const serialize = (xs) => xs.map((e) => e.filter(Boolean).join(" ")).join("; ");

export function contentSecurityPolicies({ directives, headerOnly = {}, development = {} }) {
  const base = entriesOf(directives, "directives");
  if (!base.length) fail("no directives");
  const declared = new Set(base.map(([k]) => k));
  const extra = entriesOf(headerOnly, "headerOnly");
  // A browser ignores a repeated directive, so a header-only one that repeats would look applied and not be.
  for (const [k] of extra) if (declared.has(k)) fail(`headerOnly repeats ${k}`);
  const { prepend = {}, omit = [] } = development;
  const added = new Map(entriesOf(prepend, "development.prepend"));
  for (const k of [...added.keys(), ...omit]) if (!declared.has(k)) fail(`development names ${k}, which is not in directives`);
  const dev = base.filter(([k]) => !omit.includes(k)).map(([k, v]) => (added.has(k) ? [k, added.get(k), v] : [k, v]));
  return { meta: serialize(base), header: serialize([...base, ...extra]), development: serialize(dev) };
}

const DENIED_PERMISSIONS = ["camera", "microphone", "geolocation", "payment", "usb"];

/**
 * The strict preset of a static web app: nothing inline, no eval but WebAssembly compilation, no third-party origin,
 * Trusted Types, and the hardening headers. `connect` holds every origin the page may call (empty strings are skipped;
 * none means no network at all, not even the page's own origin). `devConnect` is the dev server's reload socket.
 * `allowSelf` names the permissions the page itself keeps. `trustedTypes` optionally names the exact Trusted Types
 * policies the page may create (empty/omitted keeps `'none'`; `"default"` is refused because it runs on every plain
 * string at a sink, undoing the rule). `comment` heads `_headers`. Returns `policies` for `cspPlugin` and `headers`
 * for `staticSitePlugin`.
 */
export function strictStaticPolicy({ connect = [], devConnect = "", allowSelf = [], trustedTypes = [], comment }) {
  const origins = connect.filter(Boolean);
  // A space would add a second source to the list.
  for (const o of origins) if (/\s/.test(o)) fail(`bad connect origin ${JSON.stringify(o)}`);
  for (const n of allowSelf) if (!NAME.test(n)) fail(`bad permission name ${JSON.stringify(n)}`);
  if (!Array.isArray(trustedTypes)) fail("trustedTypes must be an array");
  const seen = new Set();
  for (const n of trustedTypes) {
    if (typeof n !== "string" || n === "default" || !POLICY.test(n)) fail(`bad trusted-types policy name ${JSON.stringify(n)}`);
    if (seen.has(n)) fail(`duplicate trusted-types policy name ${JSON.stringify(n)}`);
    seen.add(n);
  }
  const policies = contentSecurityPolicies({
    directives: {
      "default-src": "'none'",
      "base-uri": "'none'",
      "object-src": "'none'",
      "form-action": "'none'",
      "script-src": "'self' 'wasm-unsafe-eval'",
      "connect-src": origins.length ? origins.join(" ") : "'none'",
      "worker-src": "'self'",
      "style-src": "'self'",
      "img-src": "'self' data:",
      "font-src": "'self'",
      "manifest-src": "'self'",
      "require-trusted-types-for": "'script'",
      "trusted-types": trustedTypes.length ? trustedTypes.join(" ") : "'none'",
    },
    headerOnly: { "frame-ancestors": "'none'" },
    development: { prepend: { "connect-src": devConnect }, omit: ["require-trusted-types-for", "trusted-types"] },
  });
  const permissions = [...DENIED_PERMISSIONS.filter((n) => !allowSelf.includes(n)).map((n) => `${n}=()`), ...allowSelf.map((n) => `${n}=(self)`)].join(", ");
  const headers = {
    comment,
    rules: [
      {
        path: "/*",
        headers: {
          "Content-Security-Policy": policies.header,
          "Strict-Transport-Security": "max-age=63072000; includeSubDomains",
          "Referrer-Policy": "no-referrer",
          "X-Content-Type-Options": "nosniff",
          "X-Frame-Options": "DENY",
          "Cross-Origin-Opener-Policy": "same-origin",
          "Cross-Origin-Embedder-Policy": "require-corp",
          "Cross-Origin-Resource-Policy": "same-origin",
          "Permissions-Policy": permissions,
          "Cache-Control": "no-cache",
        },
      },
      { path: "/assets/*", headers: { "Cache-Control": "public, max-age=31536000, immutable" } },
    ],
  };
  return { policies, headers };
}

/** Writes the policy into `<head>`: the dev policy on the dev server, the meta policy in a build. */
export function cspPlugin({ meta, development }) {
  if (!meta || !development) fail("cspPlugin needs the meta and development policies");
  return {
    name: "rightkit-csp",
    transformIndexHtml: {
      order: "pre",
      handler(html, ctx) {
        if (!html.includes("<head>")) throw new Error("rightkit-csp: the page has no <head> to carry the policy");
        return html.replace("<head>", () => `<head>\n    <meta http-equiv="Content-Security-Policy" content="${ctx.server ? development : meta}" />`);
      },
    },
  };
}

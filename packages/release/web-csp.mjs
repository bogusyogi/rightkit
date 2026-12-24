// Content-Security-Policy for a static web build: one directive list gives the meta-tag policy, the response-header
// policy and the dev-server policy, and a Vite plugin writes the meta tag. Every directive value comes from the app.
const NAME = /^[a-z][a-z-]*$/;
// `;` would start another directive, `"`, `<` and `>` would leave the meta attribute, a line break would leave the header.
const UNSAFE = /[;"<>\r\n]/;

function entriesOf(map, label) {
  return Object.entries(map).map(([name, value]) => {
    if (!NAME.test(name)) throw new Error(`csp: ${label} has a bad directive name ${JSON.stringify(name)}`);
    if (typeof value !== "string" || UNSAFE.test(value)) throw new Error(`csp: ${label} ${name} has a bad value ${JSON.stringify(value)}`);
    return [name, value];
  });
}

const serialize = (entries) => entries.map((entry) => entry.filter((part) => part !== "").join(" ")).join("; ");

/**
 * `directives` is the meta-tag policy, in the order written. `headerOnly` holds the directives a meta tag cannot carry.
 * `development.prepend` puts sources in front of a directive's value; `development.omit` drops directives.
 */
export function contentSecurityPolicies({ directives, headerOnly = {}, development = {} }) {
  const base = entriesOf(directives, "directives");
  if (base.length === 0) throw new Error("csp: no directives");
  const declared = new Set(base.map(([name]) => name));
  const extra = entriesOf(headerOnly, "headerOnly");
  // A browser ignores a repeated directive, so a header-only one that repeats would look applied and not be.
  for (const [name] of extra) if (declared.has(name)) throw new Error(`csp: headerOnly repeats ${name}`);
  const { prepend = {}, omit = [] } = development;
  const added = new Map(entriesOf(prepend, "development.prepend"));
  for (const name of [...added.keys(), ...omit]) {
    if (!declared.has(name)) throw new Error(`csp: development names ${name}, which is not in directives`);
  }
  const dev = base
    .filter(([name]) => !omit.includes(name))
    .map(([name, value]) => (added.has(name) ? [name, added.get(name), value] : [name, value]));
  return { meta: serialize(base), header: serialize([...base, ...extra]), development: serialize(dev) };
}

const DENIED_PERMISSIONS = ["camera", "microphone", "geolocation", "payment", "usb"];

/**
 * The strict preset of a static web app: nothing inline, no eval but WebAssembly compilation, no third-party origin,
 * Trusted Types, and the hardening headers. `connect` holds every origin the page may call (empty strings are skipped;
 * none means no network at all, not even the page's own origin). `devConnect` is the dev server's reload socket.
 * `allowSelf` names the permissions the page itself keeps. `comment` heads the `_headers` file.
 * Returns `policies` for `cspPlugin` and `headers` for `staticSitePlugin`.
 */
export function strictStaticPolicy({ connect = [], devConnect = "", allowSelf = [], comment }) {
  const origins = connect.filter((origin) => origin !== "");
  // A space would add a second source to the list.
  for (const origin of origins) if (/\s/.test(origin)) throw new Error(`csp: bad connect origin ${JSON.stringify(origin)}`);
  for (const name of allowSelf) if (!NAME.test(name)) throw new Error(`csp: bad permission name ${JSON.stringify(name)}`);
  const policies = contentSecurityPolicies({
    directives: {
      "default-src": "'none'",
      "base-uri": "'none'",
      "object-src": "'none'",
      "form-action": "'none'",
      "script-src": "'self' 'wasm-unsafe-eval'",
      "connect-src": origins.length > 0 ? origins.join(" ") : "'none'",
      "worker-src": "'self'",
      "style-src": "'self'",
      "img-src": "'self' data:",
      "font-src": "'self'",
      "manifest-src": "'self'",
      "require-trusted-types-for": "'script'",
      "trusted-types": "'none'",
    },
    headerOnly: { "frame-ancestors": "'none'" },
    development: {
      prepend: { "connect-src": devConnect },
      omit: ["require-trusted-types-for", "trusted-types"],
    },
  });
  const permissions = [
    ...DENIED_PERMISSIONS.filter((name) => !allowSelf.includes(name)).map((name) => `${name}=()`),
    ...allowSelf.map((name) => `${name}=(self)`),
  ].join(", ");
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
  if (!meta || !development) throw new Error("csp: cspPlugin needs the meta and development policies");
  return {
    name: "rightkit-csp",
    transformIndexHtml: {
      order: "pre",
      handler(html, ctx) {
        if (!html.includes("<head>")) throw new Error("rightkit-csp: the page has no <head> to carry the policy");
        const tag = `<meta http-equiv="Content-Security-Policy" content="${ctx.server ? development : meta}" />`;
        return html.replace("<head>", () => `<head>\n    ${tag}`);
      },
    },
  };
}

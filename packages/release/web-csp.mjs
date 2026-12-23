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

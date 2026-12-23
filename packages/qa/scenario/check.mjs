const SLACK = 0.5;
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const has = (v, key) => isObject(v) && Object.hasOwn(v, key);

function splitPath(path) {
  return path.match(/\[[^\]]*\]|[^.[]+/g) ?? [];
}

export function select(root, path) {
  let current = [root];
  let fanned = false;
  for (const segment of splitPath(path)) {
    const next = [];
    for (const value of current) {
      if (segment === "[*]") {
        fanned = true;
        if (Array.isArray(value)) next.push(...value);
      } else if (segment.startsWith("[")) {
        const index = Number(segment.slice(1, -1));
        if (!Array.isArray(value) || !Number.isInteger(index) || index < 0 || index >= value.length) return undefined;
        next.push(value[index]);
      } else if (has(value, segment)) next.push(value[segment]);
      else if (!fanned) return undefined;
    }
    current = next;
  }
  return fanned ? current : current[0];
}

function lookup(name, vars) {
  const dot = name.indexOf(".");
  const head = dot < 0 ? name : name.slice(0, dot);
  if (!vars.has(head)) throw new Error(`unknown variable \${${name}}`);
  if (dot < 0) return vars.get(head);
  const found = select(vars.get(head), name.slice(dot + 1));
  if (found === undefined) throw new Error(`variable path not found: \${${name}}`);
  return found;
}

export function interpolate(value, vars) {
  if (typeof value === "string") {
    const whole = /^\$\{([^}]*)\}$/.exec(value);
    if (whole) return lookup(whole[1], vars);
    return value.replace(/\$\{([^}]*)(\}?)/g, (_, name, end) => {
      if (!end) throw new Error(`unterminated \${ in ${value}`);
      const found = lookup(name, vars);
      return typeof found === "string" ? found : JSON.stringify(found);
    });
  }
  if (Array.isArray(value)) return value.map((item) => interpolate(item, vars));
  if (isObject(value)) return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, interpolate(v, vars)]));
  return value;
}

function same(a, b) {
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((v, i) => same(v, b[i]));
  if (isObject(a)) {
    const keys = Object.keys(a);
    return isObject(b) && keys.length === Object.keys(b).length && keys.every((k) => has(b, k) && same(a[k], b[k]));
  }
  return a === b;
}

const number = (v) => (typeof v === "number" ? v : typeof v === "string" && v.trim() !== "" && Number.isFinite(Number(v)) ? Number(v) : undefined);

function lengthOf(v) {
  if (Array.isArray(v)) return v.length;
  if (typeof v === "string") return Buffer.byteLength(v);
  return isObject(v) ? Object.keys(v).length : undefined;
}

export function boxOf(v) {
  if (has(v, "box") && v.box !== null) return boxOf(v.box);
  const parts = Array.isArray(v)
    ? v.map(number)
    : isObject(v)
      ? [v.x ?? v.left, v.y ?? v.top, v.width ?? v.w, v.height ?? v.h].map(number)
      : [];
  return parts.length === 4 && parts.every((n) => n !== undefined) ? parts : undefined;
}

const show = (v) => {
  const text = JSON.stringify(v) ?? "nothing";
  return text.length > 400 ? `...${text.slice(-400)}` : text;
};

function includes(got, needle) {
  if (typeof got === "string" && typeof needle === "string") return got.includes(needle);
  return Array.isArray(got) ? got.some((item) => same(item, needle)) : undefined;
}

const RULES = {
  eq: (got, want) => same(got, want),
  ne: (got, want) => !same(got, want),
  gte: (got, want) => number(got) !== undefined && number(got) >= bound(want),
  lte: (got, want) => number(got) !== undefined && number(got) <= bound(want),
  contains: (got, want) => includes(got, want) === true,
  not_contains: (got, want) => includes(got, want) === false,
  len_gte: (got, want) => lengthOf(got) >= bound(want),
  len_lte: (got, want) => lengthOf(got) <= bound(want),
  len_eq: (got, want) => lengthOf(got) === bound(want),
  not_empty: (got, want) => (got === null || lengthOf(got) === 0) !== want,
  box_inside: (got, want) => boxes(got, want, ([x, y, w, h], [ox, oy, ow, oh]) =>
    x >= ox - SLACK && y >= oy - SLACK && x + w <= ox + ow + SLACK && y + h <= oy + oh + SLACK),
  box_disjoint: (got, want) => boxes(got, want, ([x, y, w, h], [ox, oy, ow, oh]) =>
    x + w <= ox + SLACK || ox + ow <= x + SLACK || y + h <= oy + SLACK || oy + oh <= y + SLACK),
};

function bound(v) {
  const n = number(v);
  if (n === undefined) throw new Error(`a bound must be a number, got ${show(v)}`);
  return n;
}

function boxes(got, want, test) {
  const [inner, outer] = [boxOf(got), boxOf(want)];
  if (!inner || !outer) throw new Error(`a box check needs two boxes, got ${show(got)} and ${show(want)}`);
  return test(inner, outer);
}

export function check(result, expect) {
  const label = expect.path || "<result>";
  const rules = Object.keys(expect).filter((key) => key !== "path");
  const unknown = rules.filter((key) => key !== "exists" && !RULES[key]);
  if (unknown.length) throw new Error(`${label}: unknown check ${unknown.join(", ")}`);
  if (!rules.length) throw new Error(`${label}: this expectation checks nothing`);
  const got = expect.path ? select(result, expect.path) : result;
  if (expect.exists !== undefined && (got !== undefined) !== expect.exists)
    throw new Error(`${label}: exists=${got !== undefined}, expected ${expect.exists}`);
  if (expect.exists === false) {
    if (rules.length > 1) throw new Error(`${label}: exists=false stands alone`);
    return;
  }
  if (got === undefined) throw new Error(`${label}: not found in ${show(result)}`);
  for (const key of rules)
    if (key !== "exists" && !RULES[key](got, expect[key]))
      throw new Error(`${label}: expected ${key} ${show(expect[key])}, got ${show(got)}`);
}

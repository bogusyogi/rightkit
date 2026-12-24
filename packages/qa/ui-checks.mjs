import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, globSync, readFileSync } from "node:fs";
import path, { basename, relative, resolve } from "node:path";
import { contrastRatio, parseCssColor } from "./dist/index.js";

const collector = (appRoot) => {
  const violations = [];
  const add = (file, line, rule, detail) =>
    violations.push({ file: relative(appRoot, file), line, rule, detail });
  return { violations, add };
};

// A check that was given nothing to read has not passed: every list must hold something, every pattern
// must match a file and every named file must exist. Each helper refuses these by name.
const sourcesIn = (appRoot, patterns, add) => {
  const list = [patterns].flat();
  if (list.length === 0) add(resolve(appRoot), 0, "no-input", "sources lists no pattern");
  const files = list.flatMap((pattern) => {
    const found = globSync(pattern, { cwd: appRoot }).map((f) => resolve(appRoot, f));
    if (found.length === 0) add(resolve(appRoot, pattern), 0, "no-input", "sources matches no file");
    return found;
  });
  return [...new Set(files)];
};

function report(tag, violations) {
  console.error(`[${tag}] ${violations.length} violation(s):`);
  for (const v of violations) console.error(`  ${v.file}:${v.line}  ${v.rule} — ${v.detail}`);
  return 1;
}

function stripOpeningTag(element) {
  let depth = 0;
  let quote = null;
  for (let i = 0; i < element.length; i++) {
    const c = element[i];
    if (quote) {
      if (c === quote && element[i - 1] !== "\\") quote = null;
      continue;
    }
    if (c === '"' || c === "'" || c === "`") quote = c;
    else if (c === "{") depth++;
    else if (c === "}") depth--;
    else if (c === ">" && depth === 0) return element.slice(i + 1);
  }
  return "";
}

const NAMEABLE = /aria-label|aria-labelledby|title=|\{\.\.\./;

export function checkA11yContract({
  appRoot,
  announcer,
  blockingPrompts,
  stylesheet = "src/index.css",
  sources = "src/**/*.tsx",
}) {
  const { violations, add } = collector(appRoot);
  const files = sourcesIn(appRoot, sources, add);

  for (const file of files) {
    const src = readFileSync(file, "utf8");
    const lines = src.split("\n");

    const openingTag = (i, tagStart = 0) => {
      let depth = 0;
      let quote = null;
      for (let n = i; n < Math.min(lines.length, i + 60); n++) {
        const l = lines[n];
        for (let c = n === i ? tagStart : 0; c < l.length; c++) {
          const ch = l[c];
          if (quote) {
            if (ch === quote && l[c - 1] !== "\\") quote = null;
            continue;
          }
          if (ch === '"' || ch === "'" || ch === "`") quote = ch;
          else if (ch === "{") depth++;
          else if (ch === "}") depth--;
          else if (ch === ">" && depth === 0 && l[c - 1] !== "=")
            return lines.slice(i, n + 1).join("\n");
        }
      }
      return lines.slice(i, Math.min(lines.length, i + 60)).join("\n");
    };

    lines.forEach((line, i) => {
      const n = i + 1;

      if (/<button\b/.test(line)) {
        const close = lines.slice(i).findIndex((l) => /<\/button>/.test(l));
        const element = lines.slice(i, close === -1 ? i + 30 : i + close + 1).join("\n");
        if (!NAMEABLE.test(element)) {
          const children = stripOpeningTag(element).replace(/<[^>]*>/g, " ");
          const hasExpression = /\{[\s\S]*?\}/.test(children);
          const hasText = /[A-Za-z]{2,}/.test(children.replace(/\{[\s\S]*?\}/g, " "));
          if (/<(Icon|svg)\b/.test(element) && !hasText && !hasExpression) {
            add(file, n, "icon-button-unnamed", "icon-only <button> without aria-label/title");
          }
        }
      }

      if (/tabIndex=\{?["']?[1-9]/.test(line)) {
        add(file, n, "positive-tabindex", "tabIndex > 0 disrupts natural tab order");
      }

      const tagMatch = /<(div|span|li)\b/.exec(line);
      const tag = tagMatch ? openingTag(i, tagMatch.index) : "";
      const listboxOption = /\{\.\.\.\s*\w+\.getOptionProps\(/.test(tag);
      if (/onClick=/.test(tag) && !listboxOption) {
        const w4 = tag;
        if (!/role=/.test(w4) || !/onKeyDown|onKeyUp|onKeyPress/.test(w4)) {
          add(
            file,
            n,
            "click-without-keyboard",
            "onClick on non-interactive element without role + key handler",
          );
        }
      }

      const fieldMatch = /<(input|textarea)\b/.exec(line);
      if (fieldMatch) {
        const field = openingTag(i, fieldMatch.index);
        const isTextEntry =
          /<textarea\b/.test(field) ||
          !/type=\{?["']?(checkbox|radio|hidden|submit|button|file|range)/.test(field);
        const back = lines.slice(Math.max(0, i - 8), i).join("\n");
        const wrapped = back.lastIndexOf("<label") > back.lastIndexOf("</label>");
        const named = /aria-label|aria-labelledby|\{\.\.\./.test(field);
        if (isTextEntry && !named && !wrapped) {
          add(
            file,
            n,
            "input-without-label",
            "text input has no accessible name (placeholder is not a label)",
          );
        }
      }

      if (
        /outline:\s*(none|0)/.test(line) &&
        !/focus-visible/.test(lines.slice(Math.max(0, i - 3), i + 3).join(" "))
      ) {
        add(
          file,
          n,
          "focus-outline-suppressed",
          "outline removed with no focus-visible alternative nearby",
        );
      }
    });
  }

  // Leaving blockingPrompts out means the host has none; an empty list is a list that lost its files.
  if (blockingPrompts?.length === 0) add(resolve(appRoot), 0, "no-input", "blockingPrompts lists no file");
  for (const rel of blockingPrompts ?? []) {
    const path = resolve(appRoot, rel);
    if (!existsSync(path)) {
      add(path, 0, "missing-file", "blocking prompt not found");
      continue;
    }
    const source = readFileSync(path, "utf8");
    if (!/aria-live=["{]?["']?assertive/.test(source)) {
      add(path, 0, "blocking-prompt-silent", "run-blocking prompt has no assertive live region");
    }
    if (!/role="alertdialog"/.test(source)) {
      add(path, 0, "blocking-prompt-role", 'run-blocking prompt should use role="alertdialog"');
    }
  }

  const announcerPath = resolve(appRoot, announcer);
  const announcerName = basename(announcer).replace(/\.[^.]+$/, "");
  if (!existsSync(announcerPath)) {
    add(announcerPath, 0, "missing-run-announcer", `no ${announcerName} — replies are never announced`);
  } else {
    const source = readFileSync(announcerPath, "utf8");
    if (!/aria-live="polite"/.test(source)) {
      add(announcerPath, 0, "announcer-not-polite", `${announcerName} must use a polite live region`);
    }
  }

  const cssPath = resolve(appRoot, stylesheet);
  if (!existsSync(cssPath)) {
    add(cssPath, 0, "missing-file", "stylesheet not found");
  } else if (!/:focus-visible/.test(readFileSync(cssPath, "utf8"))) {
    add(cssPath, 0, "missing-focus-visible", `no :focus-visible styling in ${basename(stylesheet)}`);
  }

  if (violations.length) return report("a11y-contract", violations);
  console.log(`[a11y-contract] ok — ${files.length} components clean`);
  return 0;
}

const TARGET_OPT_OUT = /target-size-gate-allow:\s*(.+)/;

function targetOptOutNear(lines, idx) {
  for (const i of [idx, idx - 1, idx - 2]) {
    const m = lines[i]?.match(TARGET_OPT_OUT);
    if (m) return m[1].replace(/\s*\*\/\}?\s*$/, "").trim();
  }
  return null;
}

function openingTagAt(lines, startLine, tagStart) {
  let depth = 0;
  let quote = null;
  for (let n = startLine; n < Math.min(lines.length, startLine + 60); n++) {
    const l = lines[n];
    for (let c = n === startLine ? tagStart : 0; c < l.length; c++) {
      const ch = l[c];
      if (quote) {
        if (ch === quote && l[c - 1] !== "\\") quote = null;
        continue;
      }
      if (ch === '"' || ch === "'" || ch === "`") quote = ch;
      else if (ch === "{") depth++;
      else if (ch === "}") depth--;
      else if (ch === ">" && depth === 0 && l[c - 1] !== "=")
        return lines.slice(startLine, n + 1).join("\n");
    }
  }
  return lines.slice(startLine, Math.min(lines.length, startLine + 60)).join("\n");
}

function classAttrText(tag) {
  const m = /\bclass(?:Name)?\s*=\s*/.exec(tag);
  if (!m) return "";
  const i = m.index + m[0].length;
  const opener = tag[i];
  if (opener === '"' || opener === "'") {
    const end = tag.indexOf(opener, i + 1);
    return end === -1 ? tag.slice(i + 1) : tag.slice(i + 1, end);
  }
  if (opener === "{") {
    let depth = 1;
    let j = i + 1;
    for (; j < tag.length && depth > 0; j++) {
      if (tag[j] === "{") depth++;
      else if (tag[j] === "}") depth--;
    }
    return tag.slice(i + 1, j - 1);
  }
  return "";
}

function classTokens(text) {
  return (text.match(/[^\s"'`{}]+/g) ?? []).map((t) =>
    t.replace(/^[^a-zA-Z0-9[]+/, "").replace(/[^a-zA-Z0-9\]%]+$/, ""),
  );
}

function baseUtility(token) {
  let depth = 0;
  let lastColon = -1;
  for (let i = 0; i < token.length; i++) {
    const c = token[i];
    if (c === "[") depth++;
    else if (c === "]") depth--;
    else if (c === ":" && depth === 0) lastColon = i;
  }
  return lastColon === -1 ? token : token.slice(lastColon + 1);
}

function scaleToPx(suffix) {
  if (suffix === "px") return 1;
  if (/^\[.*\]$/.test(suffix)) {
    const inner = suffix.slice(1, -1);
    const px = inner.match(/^-?([\d.]+)px$/);
    if (px) return Number.parseFloat(px[1]);
    const rem = inner.match(/^-?([\d.]+)rem$/);
    if (rem) return Number.parseFloat(rem[1]) * 16;
    return null;
  }
  if (/^\d+(\.\d+)?$/.test(suffix)) return Number.parseFloat(suffix) * 4;
  return null;
}

const DIMENSION_RULES = [
  [/^h-(.+)$/, (d, px) => (d.h = px)],
  [/^w-(.+)$/, (d, px) => (d.w = px)],
  [/^size-(.+)$/, (d, px) => (d.size = px)],
  [/^p-(.+)$/, (d, px) => (d.padTop = d.padBottom = d.padLeft = d.padRight = px)],
  [/^py-(.+)$/, (d, px) => (d.padTop = d.padBottom = px)],
  [/^px-(.+)$/, (d, px) => (d.padLeft = d.padRight = px)],
  [/^pt-(.+)$/, (d, px) => (d.padTop = px)],
  [/^pb-(.+)$/, (d, px) => (d.padBottom = px)],
  [/^pl-(.+)$/, (d, px) => (d.padLeft = px)],
  [/^pr-(.+)$/, (d, px) => (d.padRight = px)],
];

function dimensionsFromClasses(rawText) {
  const tokens = classTokens(rawText).map(baseUtility);
  const d = {
    h: null,
    w: null,
    size: null,
    padTop: 0,
    padBottom: 0,
    padLeft: 0,
    padRight: 0,
    boxContent: false,
  };
  for (const token of tokens) {
    if (token === "box-content") {
      d.boxContent = true;
      continue;
    }
    for (const [re, apply] of DIMENSION_RULES) {
      const match = re.exec(token);
      if (!match) continue;
      const px = scaleToPx(match[1]);
      if (px !== null) apply(d, px);
      break;
    }
  }
  const { h, w, size, padTop, padBottom, padLeft, padRight, boxContent } = d;
  const effH = h ?? size;
  const effW = w ?? size;
  if (effH === null || effW === null) return null;
  const totalH = boxContent ? effH + padTop + padBottom : effH;
  const totalW = boxContent ? effW + padLeft + padRight : effW;
  return { h: totalH, w: totalW };
}

const INTERACTIVE_TAG = /^(button|a|input|select)$/;

export function checkTargetSize({ appRoot, floorPx = 24, sources = "src/**/*.tsx" }) {
  const { violations, add } = collector(appRoot);
  const files = sourcesIn(appRoot, sources, add);
  const exemptions = [];

  for (const file of files) {
    const src = readFileSync(file, "utf8");
    const lines = src.split("\n");

    lines.forEach((line, i) => {
      const tagMatch = /<([A-Za-z][\w.]*)\b/.exec(line);
      if (!tagMatch) return;
      const tagName = tagMatch[1];
      const tag = openingTagAt(lines, i, tagMatch.index);
      const isRoleButton = /\brole\s*=\s*["']button["']/.test(tag);
      if (!INTERACTIVE_TAG.test(tagName) && !isRoleButton) return;

      const classText = classAttrText(tag);
      if (!classText) return;
      const dims = dimensionsFromClasses(classText);
      if (!dims) return;
      if (dims.h >= floorPx && dims.w >= floorPx) return;

      const n = i + 1;
      const allowed = targetOptOutNear(lines, i);
      if (allowed) {
        exemptions.push({ file: relative(appRoot, file), line: n, reason: allowed });
        return;
      }
      add(
        file,
        n,
        "pointer-target-too-small",
        `<${tagName}${isRoleButton && !INTERACTIVE_TAG.test(tagName) ? ' role="button"' : ""}> resolves to ${dims.w}x${dims.h}px, below the ${floorPx}x${floorPx}px floor`,
      );
    });
  }

  if (exemptions.length > 0) {
    console.log(`[target-size] ${exemptions.length} exemption(s) allowed:`);
    for (const e of exemptions) console.log(`  ${e.file}:${e.line}  ${e.reason}`);
  }

  if (violations.length > 0) return report("target-size", violations);
  console.log(
    `[target-size] ok — ${files.length} components clean, pointer targets stay >= ${floorPx}x${floorPx}px`,
  );
  return 0;
}

const MOTION_STYLE_KEY =
  /\b(transition|transitionProperty|transitionDuration|transitionTimingFunction|transitionDelay|animation|animationName|animationDuration|animationIterationCount|animationTimingFunction|animationDelay|animationPlayState)\s*:/;
const MOTION_OPT_OUT = /motion-gate-allow:\s*(.+)/;

function motionOptOutNear(lines, idx) {
  for (const i of [idx, idx - 1, idx - 2]) {
    const m = lines[i]?.match(MOTION_OPT_OUT);
    if (m) return m[1].trim();
  }
  return null;
}

export function checkMotion({ appRoot, stylesheet = "src/index.css", sources = "src/**/*.tsx" }) {
  const { violations, add } = collector(appRoot);

  const cssPath = resolve(appRoot, stylesheet);
  if (!existsSync(cssPath)) {
    add(cssPath, 0, "missing-file", "stylesheet not found");
    return report("motion", violations);
  }
  const css = readFileSync(cssPath, "utf8");

  const mediaIdx = css.indexOf("@media (prefers-reduced-motion: reduce)");
  if (mediaIdx === -1) {
    add(cssPath, 0, "missing-reduced-motion-block", "no global prefers-reduced-motion: reduce block");
  } else {
    const openIdx = css.indexOf("{", mediaIdx);
    let depth = 0;
    let closeIdx = -1;
    for (let i = openIdx; i < css.length; i++) {
      if (css[i] === "{") depth++;
      else if (css[i] === "}") {
        depth--;
        if (depth === 0) {
          closeIdx = i;
          break;
        }
      }
    }
    const block = closeIdx === -1 ? "" : css.slice(mediaIdx, closeIdx + 1);
    const line = css.slice(0, mediaIdx).split("\n").length;

    const selectorPart = block.slice(0, block.indexOf("{", block.indexOf("{") + 1));
    for (const sel of ["*::before", "*::after"]) {
      if (!selectorPart.includes(sel)) {
        add(cssPath, line, "reduced-motion-selector-gap", `block does not target ${sel}`);
      }
    }
    if (!/(^|[,\s{])\*(\s*[,{])/.test(selectorPart)) {
      add(cssPath, line, "reduced-motion-selector-gap", "block does not target the bare * selector");
    }

    for (const prop of [
      "animation-duration",
      "animation-iteration-count",
      "transition-duration",
      "scroll-behavior",
    ]) {
      if (!new RegExp(`${prop}\\s*:`).test(block)) {
        add(cssPath, line, "reduced-motion-property-gap", `block does not clamp ${prop}`);
      }
    }
  }

  const files = sourcesIn(appRoot, sources, add);

  for (const file of files) {
    const src = readFileSync(file, "utf8");
    const lines = src.split("\n");

    let searchFrom = 0;
    for (;;) {
      const openTag = src.indexOf("style={{", searchFrom);
      if (openTag === -1) break;
      const bodyStart = openTag + "style={{".length;
      let depth = 2;
      let i = bodyStart;
      for (; i < src.length && depth > 0; i++) {
        if (src[i] === "{") depth++;
        else if (src[i] === "}") depth--;
      }
      const body = src.slice(bodyStart, i - 2);
      if (MOTION_STYLE_KEY.test(body)) {
        const line = src.slice(0, openTag).split("\n").length;
        const allowed = motionOptOutNear(lines, line - 1);
        if (allowed) {
          console.log(
            `[motion] allowed inline motion at ${relative(appRoot, file)}:${line} — ${allowed}`,
          );
        } else {
          add(
            file,
            line,
            "inline-motion-style",
            "inline style={{ ... }} sets transition/animation — the reduced-motion clamp cannot reach it",
          );
        }
      }
      searchFrom = i;
    }

    const declRe =
      /(?:function\s+([A-Za-z_$][\w$]*)\s*\(|const\s+([A-Za-z_$][\w$]*)\s*=\s*(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>)/g;
    for (const m of src.matchAll(declRe)) {
      const name = m[1] ?? m[2];
      if (!name) continue;
      const braceIdx = src.indexOf("{", m.index + m[0].length - 1);
      if (braceIdx === -1) continue;
      let depth = 1;
      let i = braceIdx + 1;
      for (; i < src.length && depth > 0; i++) {
        if (src[i] === "{") depth++;
        else if (src[i] === "}") depth--;
      }
      const body = src.slice(braceIdx, i);
      const selfSchedule = new RegExp(`setTimeout\\s*\\(\\s*${name}\\b`);
      if (selfSchedule.test(body)) {
        const line = src.slice(0, m.index).split("\n").length;
        const allowed = motionOptOutNear(lines, line - 1);
        if (allowed) {
          console.log(
            `[motion] allowed setTimeout loop at ${relative(appRoot, file)}:${line} — ${allowed}`,
          );
        } else {
          add(
            file,
            line,
            "setTimeout-animation-loop",
            `${name} re-schedules itself via setTimeout — bypasses the CSS reduced-motion clamp`,
          );
        }
      }
    }
  }

  if (violations.length) return report("motion", violations);
  console.log(
    `[motion] ok — reduced-motion block covers *, *::before, *::after; ${files.length} components clean`,
  );
  return 0;
}

function tokensIn(block) {
  const out = {};
  for (const m of block.matchAll(/--(color-[a-z0-9-]+)\s*:\s*(#[0-9a-fA-F]{3,8})\s*;/g)) {
    out[m[1]] = m[2];
  }
  return out;
}

function extractThemes(css, palettes) {
  const themeBlock = css.slice(css.indexOf("@theme {"));
  const base = tokensIn(themeBlock.slice(0, themeBlock.indexOf("\n}")));
  const themes = [{ name: "dark (default)", tokens: base }];
  for (const m of css.matchAll(/(:root\[[^{]*?\])\s*\{([^}]*)\}/g)) {
    const overrides = tokensIn(m[2]);
    if (Object.keys(overrides).length === 0) continue;
    const name = m[1].replace(/:root|\[data-|\]|"/g, "").replace(/\]\[/g, " ");
    themes.push({ name, tokens: { ...base, ...overrides } });
  }
  const strip = (record) =>
    Object.fromEntries(Object.entries(record).map(([name, value]) => [name.replace(/^--/, ""), value]));
  for (const [id, palette] of Object.entries(palettes)) {
    themes.push({ name: `${id} dark`, tokens: { ...base, ...strip(palette.dark) } });
    themes.push({ name: `${id} light`, tokens: { ...base, ...strip(palette.light) } });
  }
  return themes;
}

function rgbOf(value) {
  const color = parseCssColor(value);
  if (!color) throw new Error(`check-contrast: cannot parse colour ${value}`);
  return color;
}

export function checkContrast({ appRoot, stylesheet, palettes, pairs }) {
  const { violations, add } = collector(appRoot);
  const cssPath = resolve(appRoot, stylesheet);
  const palettePath = palettes ? resolve(appRoot, palettes) : null;
  if (!pairs?.length) add(resolve(appRoot), 0, "no-input", "pairs lists no colour pair");
  if (!existsSync(cssPath)) add(cssPath, 0, "missing-file", "stylesheet not found");
  if (palettePath && !existsSync(palettePath)) add(palettePath, 0, "missing-file", "palettes file not found");
  if (violations.length) return report("contrast", violations);

  const css = readFileSync(cssPath, "utf8");
  const colourSets = palettePath ? JSON.parse(readFileSync(palettePath, "utf8")) : {};
  if (palettePath && Object.keys(colourSets).length === 0) add(palettePath, 0, "no-input", "palettes file lists no palette");

  const failures = [];
  let checked = 0;
  const themes = extractThemes(css, colourSets);
  for (const [fg, bg, , what] of pairs) {
    if (!themes.some((theme) => theme.tokens[fg] && theme.tokens[bg])) {
      add(cssPath, 0, "no-input", `no theme defines both ${fg} and ${bg} (${what})`);
    }
  }
  for (const theme of themes) {
    for (const [fg, bg, floor, what] of pairs) {
      const f = theme.tokens[fg];
      const b = theme.tokens[bg];
      if (!f || !b) continue;
      checked += 1;
      const r = contrastRatio(rgbOf(f), rgbOf(b));
      if (r + 1e-9 < floor) {
        failures.push({ theme: theme.name, what, fg, f, bg, b, r, floor });
      }
    }
  }

  if (failures.length > 0) {
    console.error(`[contrast] ${failures.length} pair(s) below their WCAG floor:\n`);
    for (const x of failures) {
      console.error(
        `  ${x.theme.padEnd(16)} ${x.what.padEnd(28)} ${x.fg}(${x.f}) on ${x.bg}(${x.b}) = ${x.r.toFixed(2)}:1, need ${x.floor}:1`,
      );
    }
    return 1;
  }
  if (violations.length) return report("contrast", violations);
  console.log(`[contrast] ok — ${checked} token pairs clear WCAG AA across all themes`);
  return 0;
}

const SPEC_RE =
  /(?:import|export)\s+(?:[\w{}*\s,]+\s+from\s+)?['"]([^'"]+)['"]|require\(\s*['"]([^'"]+)['"]\s*\)|import\(\s*['"]([^'"]+)['"]\s*\)/g;

function resolveSpecifier(fileset, importer, spec) {
  if (!spec.startsWith(".")) return null;
  const base = path.normalize(path.join(path.dirname(importer), spec));
  for (const cand of [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    path.join(base, "index.ts"),
    path.join(base, "index.tsx"),
  ]) {
    const normalized = cand.split(path.sep).join("/");
    if (fileset.has(normalized)) return normalized;
  }
  return null;
}

export function checkOrphanModules({ cwd = process.cwd(), src = "src", entries, baseline = [] }) {
  const entry = new Set(entries);
  const known = new Set(baseline);

  const files = execFileSync("git", ["ls-files", src], { cwd, encoding: "utf8" })
    .split("\n")
    .filter((f) => /\.tsx?$/.test(f) && existsSync(resolve(cwd, f)));

  const fileset = new Set(files);

  const unread = [];
  if (files.length === 0) unread.push(`src matches no tracked module: ${src}`);
  if (entry.size === 0) unread.push("entries lists no module");
  for (const f of entry) if (!fileset.has(f)) unread.push(`entries names no tracked module: ${f}`);
  // An empty baseline is the normal case; a name in it that is no module is stale.
  for (const f of known) if (!fileset.has(f)) unread.push(`baseline names no tracked module: ${f}`);
  if (unread.length > 0) {
    console.error(`[orphan-modules] FAIL, ${unread.length} input(s) with nothing to check:`);
    for (const problem of unread) console.error(`  ${problem}`);
    return 1;
  }

  const imports = new Map();
  for (const f of files) {
    let text;
    try {
      text = readFileSync(resolve(cwd, f), "utf8");
    } catch {
      continue;
    }
    const targets = new Set();
    for (const m of text.matchAll(SPEC_RE)) {
      const spec = m[1] ?? m[2] ?? m[3];
      const target = resolveSpecifier(fileset, f, spec);
      if (target && target !== f) targets.add(target);
    }
    imports.set(f, targets);
  }

  const reachable = new Set();
  const queue = [...entry].filter((f) => fileset.has(f));
  while (queue.length > 0) {
    const cur = queue.pop();
    if (reachable.has(cur)) continue;
    reachable.add(cur);
    for (const next of imports.get(cur) ?? []) if (!reachable.has(next)) queue.push(next);
  }

  const orphans = files.filter(
    (f) => !entry.has(f) && !f.endsWith(".d.ts") && !reachable.has(f),
  );

  const fresh = orphans.filter((f) => !known.has(f));
  const fixed = [...known].filter((f) => !orphans.includes(f) && fileset.has(f));

  if (fixed.length > 0) {
    console.log(
      `[orphan-modules] ${fixed.length} baseline entr${fixed.length === 1 ? "y" : "ies"} now reachable — remove from ORPHAN_BASELINE:`,
    );
    for (const f of fixed) console.log(`  ${f}`);
  }
  if (fresh.length > 0) {
    console.error(
      `[orphan-modules] FAIL — ${fresh.length} new module(s) have no production importer.\n` +
        "Built and tested is not the same as reachable. Wire it up or delete it.",
    );
    for (const f of fresh) console.error(`  ${f}`);
    return 1;
  }

  console.log(
    `[orphan-modules] ok — ${files.length} modules scanned, ` +
      `${orphans.length} known orphans, 0 new (baseline ${known.size})`,
  );
  return 0;
}

export function checkMarkupContract({ appRoot, tag, surfaces, passed }) {
  const { violations, add } = collector(appRoot);

  function read(rel) {
    const p = resolve(appRoot, rel);
    if (!existsSync(p)) {
      add(p, 0, "missing-file", `expected file ${rel} not found`);
      return "";
    }
    return readFileSync(p, "utf8");
  }

  if (!surfaces?.length) add(resolve(appRoot), 0, "no-input", "surfaces lists no file");
  for (const { file, checks } of surfaces ?? []) {
    const content = read(file);
    if (!checks?.length) add(resolve(appRoot, file), 0, "no-input", "surface lists no check");
    for (const { needle, allOf = [needle], rule, detail } of checks ?? []) {
      if (allOf.length === 0 || allOf.some((wanted) => !wanted)) {
        add(resolve(appRoot, file), 0, "no-input", `check ${rule} names no text to find`);
        continue;
      }
      if (allOf.every((wanted) => content.includes(wanted))) continue;
      const first = allOf.length === 1 ? allOf[0].split("\n")[0] : null;
      const line = first === null ? 0 : content.split("\n").findIndex((l) => l.includes(first)) + 1;
      add(resolve(appRoot, file), line, rule, detail);
    }
  }

  if (violations.length) return report(tag, violations);
  console.log(`[${tag}] ok — ${passed}`);
  return 0;
}

const digestOf = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

export function checkLockedFiles({ appRoot, files, detail = "locked file changed" }) {
  const { violations, add } = collector(appRoot);
  if (Object.keys(files).length === 0) add(resolve(appRoot, "."), 0, "locked-file", "files lists no locked file");
  for (const [file, expected] of Object.entries(files)) {
    const target = resolve(appRoot, file);
    if (!existsSync(target)) add(target, 0, "locked-file", "locked file is missing");
    else if (digestOf(target) !== expected) add(target, 0, "locked-file", detail);
  }
  if (violations.length) return report("locked-files", violations);
  console.log(`[locked-files] ok, ${Object.keys(files).length} files match`);
  return 0;
}

/**
 * `values` are the colours a token file must hold, `aliases` the tokens that must equal another token,
 * and `reserved` a token name only `allowedFiles` may mention.
 */
export function checkColourRoles({ appRoot, tokens, values = {}, aliases = {}, reserved, allowedFiles = [], sources = "src/**/*.{ts,tsx}" }) {
  const { violations, add } = collector(appRoot);
  const tokenFile = resolve(appRoot, tokens);
  if (!existsSync(tokenFile)) {
    add(tokenFile, 0, "colour-roles", "token file is missing");
    return report("colour-roles", violations);
  }
  const theme = JSON.parse(readFileSync(tokenFile, "utf8"));
  if (!reserved && Object.keys(values).length + Object.keys(aliases).length === 0) {
    add(tokenFile, 0, "colour-roles", "values, aliases and reserved name nothing to check");
  }
  for (const [name, of] of Object.entries(aliases)) {
    if (theme[of] === undefined) add(tokenFile, 0, "colour-roles", `alias "${name}" names the missing token "${of}"`);
  }
  for (const file of allowedFiles) {
    if (!existsSync(resolve(appRoot, file))) add(resolve(appRoot, file), 0, "colour-roles", "allowed file is missing");
  }
  const expected = { ...values, ...Object.fromEntries(Object.entries(aliases).map(([name, of]) => [name, theme[of]])) };
  for (const [name, value] of Object.entries(expected)) {
    if (theme[name] !== value) add(tokenFile, 0, "colour-roles", `token "${name}" is ${theme[name]}, expected ${value}`);
  }
  const allowed = new Set(allowedFiles);
  const files = reserved ? sourcesIn(appRoot, sources, add) : [];
  for (const file of files) {
    if (allowed.has(relative(appRoot, file).split(path.sep).join("/"))) continue;
    if (readFileSync(file, "utf8").includes(reserved)) add(file, 0, "colour-roles", `uses ${reserved}, which is reserved`);
  }
  if (violations.length) return report("colour-roles", violations);
  console.log("[colour-roles] ok");
  return 0;
}

const pick = (value, [key, ...rest]) => {
  if (key === undefined) return [value];
  if (key === "*") return (value ?? []).flatMap((item) => pick(item, rest));
  return pick(value?.[key], rest);
};

/**
 * No shipped name, asset or public text may match `pattern`, and no source line may match `claims.pattern`.
 * `identity` reads values from files by dotted JSON `fields` (`*` walks an array) or a `capture` expression;
 * `keys` checks every line of `keys.files` naming a key, and the value line under a plist `<key>`.
 * File lists are git pathspecs. Every input must be there to be checked: an empty list, a pathspec of `keys`
 * or `claims` matching no tracked file, `images` matching none, a missing document or a missing identity
 * value is refused by name.
 */
export function checkForbiddenNames({ repoRoot, pattern, identity = [], keys, images, documents = [], claims }) {
  const violations = [];
  const add = (file, line, detail) => violations.push({ file, line, rule: "forbidden-name", detail });
  const read = (file) => readFileSync(resolve(repoRoot, file), "utf8");
  // `git ls-files` with no pathspec lists everything, so an empty list is refused before it is asked.
  const listed = (specs) =>
    execFileSync("git", ["ls-files", "--", ...specs], { cwd: repoRoot, encoding: "utf8" }).split("\n").filter(Boolean);
  const eachTracked = (specs = [], what) => {
    if (specs.length === 0) add(what, 0, "lists no pathspec");
    const found = specs.flatMap((spec) => {
      const files = listed([spec]);
      if (files.length === 0) add(spec, 0, `${what} matches no tracked file`);
      return files;
    });
    return [...new Set(found)];
  };
  const present = (file, what) => {
    const there = existsSync(resolve(repoRoot, file));
    if (!there) add(file, 0, `${what} is missing`);
    return there;
  };
  const matching = (file, expression, what) => {
    read(file).split("\n").forEach((line, index) => {
      if (expression.test(line)) add(file, index + 1, `${what}: ${line.trim().slice(0, 120)}`);
    });
  };
  if (identity.length + documents.length === 0 && !keys && !images && !claims) add(".", 0, "nothing to check");
  for (const { what, file, fields, capture } of identity) {
    if (!fields?.length && !capture) add(file, 0, `${what} names no field or capture`);
    if (!present(file, what)) continue;
    const text = read(file);
    const values = [];
    if (capture) {
      const captured = text.match(capture)?.[1];
      if (!captured) add(file, 0, `${what} is missing: ${capture} captures nothing`);
      else values.push(captured);
    }
    const json = fields?.length ? JSON.parse(text) : undefined;
    for (const field of fields ?? []) {
      const found = pick(json, field.split("."));
      if (found.length === 0 || found.some((value) => value === undefined || value === null || value === "")) {
        add(file, 0, `${what} is missing: field ${field}`);
      }
      values.push(...found);
    }
    const value = values.join(" | ");
    if (pattern.test(value)) add(file, 0, `${what} matches: ${value}`);
  }
  if (keys) {
    if (!keys.names?.length) add("keys.names", 0, "lists no key");
    const files = eachTracked(keys.files, "keys.files");
    let named = 0;
    for (const file of files) {
      const lines = read(file).split("\n");
      lines.forEach((line, index) => {
        for (const key of keys.names ?? []) {
          if (!line.includes(key)) continue;
          named += 1;
          const value = line.includes(`<key>${key}</key>`) ? (lines[index + 1] ?? "") : line;
          if (pattern.test(value)) add(file, index + 1, `${key} matches: ${value.trim().slice(0, 120)}`);
        }
      });
    }
    if (files.length > 0 && named === 0) add(keys.files.join(", "), 0, `no line names ${(keys.names ?? []).join(", ")}`);
  }
  let assets = [];
  if (images) {
    const specs = images.files ?? [];
    // Image extensions are alternatives: the set as a whole must hold a file.
    assets = specs.length ? listed(specs).filter((file) => !(images.exclude ?? []).some((prefix) => file.startsWith(prefix))) : [];
    if (assets.length === 0) add("images.files", 0, `matches no tracked file: ${specs.join(", ")}`);
  }
  for (const file of assets) {
    if (pattern.test(basename(file))) add(file, 0, "image file name matches");
    if (file.endsWith(".svg") && pattern.test(read(file))) add(file, 0, "SVG contents match");
  }
  for (const file of documents) {
    if (present(file, "public document")) matching(file, pattern, "public document matches");
  }
  const shipped = claims ? eachTracked(claims.sources, "claims.sources") : [];
  for (const file of shipped) matching(file, claims.pattern, "shipped source matches");
  if (violations.length) return report("forbidden-names", violations);
  console.log(`[forbidden-names] ok, ${identity.length} names, ${assets.length} images, ${documents.length} documents, ${shipped.length} source files`);
  return 0;
}


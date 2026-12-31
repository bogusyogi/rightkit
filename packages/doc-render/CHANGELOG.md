# Changelog

## 0.2.5

- Faster: parsing plain Markdown takes a tenth of the time or less (1,000 paragraphs: 380 to 700 ms before, 39 ms after; 4,000: 2.8 s before, 0.2 s after). Smart quotes run the natural-language parser only on blocks with a mark that needs it, and the definition-list step no longer reads all later paragraphs again for each paragraph. The tree is the same: 874 documents (11.7 MB) compared.

## 0.2.4

- Security: `parse5` 8.1.1 (GHSA-wp8c-jm64-5g84). HTML with two low surrogates in a row made the parser throw.
- Fixed: the package builds on Windows; its build used the Unix `cp`.

## 0.2.3 (unpublished)

- New subpath `link`: `safeLinkHref` alone, from `@rightkit/agent-ui-web` (new dependency). Addresses are judged with entities decoded; quotes in relative links are encoded instead of refused. Not compiled.
- Added normalizeMarkdownSource: LF line endings and no blank lines at the end.
- Requires `dompurify` ^3.4.18 (GHSA-qm7q-q8h9-jg8q).

## 0.2.2 — unpublished staging

- Removed (Adrian, 2026-11-03: end-to-end tests only; a built harness page on a dev server is not end to end): the real-browser tests against a harness page, their harness, `test/` (harness, SSR and Shiki browser pages), the `test:browser` script and the devDependencies `@rightkit/qa-chrome`, `esbuild`, `react-dom` and `@types/react-dom`. Nothing shipped changes.

- Issue #1182: consumers must override `micromark-extension-math>katex` (remark-math pulls katex 0.16.x, inside GHSA-238p-pmpm-9mq7, vulnerable >=0.11.0 <0.18.2; a library cannot carry a pnpm override). The README states the override. New bin `rightkit-doc-render-check-katex [lockfile ...]` reads a `pnpm-lock.yaml` or `package-lock.json`, exits 1 when it resolves katex below 0.18.2 next to `@rightkit/doc-render`, and prints the override to add.

- Issue #812: `remarkHighlight` gives the `highlight` node and every text node it splits from a positioned text node a `position` (start and end offsets, line and column), so source-preserving editors can map the selection.
- Issue #395: `sanitizeFullHtmlDocument(html, { allowMedia, allowSvg, allowForms, beforeSanitize })` sanitizes a whole document; every addition defaults off, `beforeSanitize` runs on the unsanitized parsed tree before any removal, and `base`, `meta`, `link`, `style` and scripts are never admitted.
- Issue #395: `sanitizeKatexHtml` (MathML and styled spans with inline SVG) and `sanitizeMermaidSvg` (SVG drawing elements only; no `foreignObject`, `image`, `use` or links) profiles; `style` keeps only an allowlist of CSS declarations through `filterStyle`. `URI_ATTRIBUTES` is exported from `security` for these profiles.

## 0.2.1 — unpublished staging

- Add `sanitizeShikiHtml` & fixed-code `ShikiSanitizationError` for classic Shiki 4.5 dual-theme HTML, with guarded parse5 8.0.1 parsing, strict source/structure/CSS validation & bounded fixed-tag serialization.
- Add opt-in `@rightkit/doc-render/shiki.css` with scoped theme colors & font resets. Existing sanitizer/CSS defaults & source/copy behavior remain unchanged.
- Document original-source text fallback with highlighting-failed notice for unsupported output & finite limits; add real-producer fixture & adversarial test sources.

## 0.2.0 (2026-10-17)

- Sanitizer policy hooks (#395): `safeLinkHref(href, { allowTel, allowRelative })` and `sanitizeHtml`/`sanitizeMarkdownHtml(html, { allowTel, allowRelative, resolveImageSrc })`. Both link additions default off; tag, attribute and CSS allowlists are unchanged, and `javascript:`, `data:`, `srcdoc`, event handlers and styles stay refused. `resolveImageSrc` runs on relative image sources only; its return value is host-trusted.
- `==highlight==` support (`highlight: true` parse option, `remarkHighlight`, rendered as `<mark>`), 8 MiB byte-capped parse cache (`configureMarkdownParseCache`, `getMarkdownParseCacheBytes`), and `renderMarkdownToHtml` (HTML string with the same policies) (#395).
- `MarkdownRenderer` `components`, `classNames`, `onText`, `linkPolicy`, `htmlPolicy`, `parseOptions` props (#631).
- `parseToTree(source, options)`: `smartypants`, `frontmatter`, `citations`, `wikiLinks`, `defLists`, `softBreaks: "preserve"`, `emailAutolinks`, `highlight`; bare autolinks carry `data.autolink` (#632). Defaults are unchanged. The cache key includes the options.
- `CodeBlock` with language label and copy button (#633).
- Not shipped under #395: Shiki/KaTeX/Mermaid-SVG sanitizer profiles and the full-document visual sanitizer with `<style>` (would admit new tags, attributes or CSS properties the issue does not enumerate).

## 0.1.6

- Republish with `dist/` present. 0.1.5 was published from an unbuilt tree and cannot be imported (exports point at ./dist/index.js); do not pin 0.1.5. `prepack` now builds.

## 0.1.5 — 2026-10-10

- Test-only: the real-browser e2e harness imports `@rightkit/qa-chrome` directly; the devDependency moves from the `@rightkit/qa` facade (`@rightkit/qa/chrome` re-exports it). No runtime change.

## 0.1.4 — 2026-10-09

- Removed the unused `mermaid` and `katex` dependencies (no references in `src`, `test` or `styles`). No runtime change; the production dependency closure shrinks for every consumer.

## 0.1.3 — 2026-10-07

- Test-only: the real-browser e2e harness launches Chrome for Testing through `@rightkit/qa/chrome` (`RIGHTKIT_CHROME_FOR_TESTING` overrides; skips with install instructions when missing, never regular Chrome) and closes gracefully (CDP `Browser.close`, SIGTERM, SIGKILL last) with its temp profile removed. No runtime change.

## 0.1.2 — 2026-10-07

- Every relative import in `dist` carries its `.js` extension (compiled with NodeNext), so the package loads under plain Node ESM (e.g. Vitest without inlining).
- The Shiki Oniguruma WASM URL (`shiki/onig.wasm?url`) is imported lazily on first highlighter build, not at module load; bundlers still emit the asset. `configureShikiWasm(url)` lets a host serve the WASM itself.

## 0.1.1 — 2026-10-07

- `buildBlocks(nodes, { hintPrefixes })` limits which `<!-- PREFIX: KIND -->` comments count as explicit hints (default `["doc", "viewright"]`). ViewRight passes `["viewright"]` for exact parity.

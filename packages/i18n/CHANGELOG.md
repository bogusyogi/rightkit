# Changelog

## 0.2.3

- Fix: `Provider` now tracks the last successfully persisted locale separately (updated in save-chain order even for superseded saves), so overlapping failed `setLocale` writes always roll back locale, catalog and document direction to the actual stored choice instead of an unsaved intermediate selection.
- Fix: `Provider` now resolves startup precedence between an uncached `initialLocale` load and `persistence.load()`, so a slower `initialLocale` fetch completing after a restored choice cannot overwrite the restored locale.

## 0.2.2

- `useLocaleChoice` (with `settled`), `followedChoice` and `dateLocale`, listed under 0.2.1, are first published here: 0.2.1 on npm lacks them.

## 0.2.1
- `useLocaleChoice` takes `settled`: a host read that ended with no stored language follows the system. `followedChoice` is that rule. Moved from an app; additive. Written, not compiled.


- `createI18n` returns `useLocaleChoice` and `dateLocale`. Moved from an app; additive. Written, not compiled.
- Issue #416 (Pulse Windows port): the Rust pair `rightkit-i18n` now loads these catalogs in native code. No change to the TypeScript runtime.

## 0.2.0 (2026-10-17)

Added (#616, CodeRight port; additive):
- `locales` option (`{ id, name, englishName, aliases? }`) and `normalizeLocale(tag)`: exact id or alias first, then the longest prefix (`zh-CN` -> `zh`, `zh-hant-TW` -> `zh-hant`). `useI18n()` and the returned object expose `locales`.
- `persistence` option (`load(): Promise<Locale | undefined>`, `save(locale)`). The stored tag is restored after mount without saving. `setLocale` saves the chosen language; a failed save restores the previous language, sets `saveError` and rejects. `useI18n()` adds `saving` and `saveError`.
- Function messages: a catalog value may be a function. `t(locale, key, { args })` calls it with `args`; `useI18n().t` types them through the catalog.

Tests: `locale registry, persistence and function messages` in `src/index.test.tsx`. Not built or run; verification is the root integration batch. `dist/` is not regenerated.

## 0.1.1 - unreleased

- Added a synchronous `t(locale, key, { fallback }?)` and `isLoaded(locale)` to the object `createI18n` returns (rightkit#241, for Ember), for code outside React such as command handlers and plain modules. It reads only catalogs already loaded (the default locale, plus any passed to `loadLocale` or set through the provider) and never loads. `key` is an exact top-level key (a source string may contain dots) or a dotted path. Resolution is the locale's catalog, then the default catalog, then `options.fallback`, then the key itself, so a source string used as the key reads as itself when untranslated. Non-string values count as missing; an empty string is a translation. Additive: `useI18n().t` (the catalog object) is unchanged. New exported type `TranslateOptions`. Test: `translates synchronously from loaded catalogs with fallbacks` in `src/index.test.tsx`. Not built or run; verification is the CI run. `dist/` is not regenerated.

## 0.1.0

- Initial release: `createI18n`, `mergeCatalog`, provider and `useI18n`.

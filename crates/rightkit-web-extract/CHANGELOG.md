# Changelog

## 0.1.2 (unpublished)

- A redirect is resolved with the `url` crate and has to lead to an http(s) address. Not compiled. (audit 022-1)
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1

- Added the fetch tiers (`fetch`, `net`, `browser`, `tls`, `tls_ffi`) behind the `ArticleNet` and `BrowserHost` traits. Additive: `article_extract_from_html_filtered` joins `article_extract_from_html`.

## 0.1.0 (unreleased)

- First RightKit release, moved from ScrapeRight (engine extraction/article.rs, article_parse.rs, content_filters.rs).

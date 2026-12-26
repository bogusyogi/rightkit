# Changelog

## 0.1.4

- The number before this one is on crates.io with other code: everything since that publication is in this version.

- An article keeps its text when it contains a word such as "terms", "share" or "related", or a few `|`. The boilerplate rule took a page's whole text, which is one line, for a boilerplate line. It now removes only lines of up to 150 characters, and the menu rule only lines with a bar at least every 40 characters.
- A redirect is resolved with the `url` crate and has to lead to an http(s) address. Not compiled. (audit 022-1)

## 0.1.2

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1

- Added the fetch tiers (`fetch`, `net`, `browser`, `tls`, `tls_ffi`) behind the `ArticleNet` and `BrowserHost` traits. Additive: `article_extract_from_html_filtered` joins `article_extract_from_html`.

## 0.1.0 (unreleased)

- First RightKit release, moved from ScrapeRight (engine extraction/article.rs, article_parse.rs, content_filters.rs).

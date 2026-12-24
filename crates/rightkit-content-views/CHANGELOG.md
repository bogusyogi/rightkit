# Changelog

## 0.1.0

- Embedded content views with per-slot profiles, an origin rule, capped popups and denied downloads, moved from a host. Not compiled or run.
- `data:` is no longer exempt from the allow rule, and `blob:` is judged by the origin that made it. Popups follow the view's navigation and download rules; a popup's own popups are refused.
- `ContentViews::new` takes a `ViewsConfig` (parent, prefix, popup prefix, popup cap). `Rect::clamped` replaces NaN.

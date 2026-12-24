# Changelog

## 0.1.0

- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
- `ContentPlanStore`: the calendar, manual draft, hook test, variant and caption signature stores of rightkit-content-plan over the channel store, through the application's `StoreHost`.

# Changelog

## 0.1.0

- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
- New. `PublishStore`: the SQL behind the store traits of `rightkit-social-publish` (accounts, deletion requests, pacing, the publish job table and queue, the phase machine), `create_job_table` for schema step 5, and `StorePublishGate` (text gate on every text of a post, claim check from the host). A token the platform refuses marks a connected account `reauth_required`. The account erase list and the publish role check come from the host.

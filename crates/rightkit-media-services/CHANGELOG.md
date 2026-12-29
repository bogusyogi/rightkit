# Changelog

## 0.3.2

- Fixed: include `tests/fixtures/services.json` in the published crate manifest so unit tests compile from the unpacked archive.

## 0.3.1

- Additive: `Hub::navigation_policy` and `Hub::set_navigation_policy_override` for a per-run, non-persisted navigation policy override falling back to `registry.defaults.navigation_policy`.

## 0.3.0

- **Breaking:** `warmSeconds` absent or `null` is no time limit (was 120 s), and `maxWarm` absent is no cap (was 1): parked services stay until the host sees memory running short and calls `Hub::release_oldest`. `Defaults::warm_seconds` and `Defaults::max_warm` are `Option`s, `Service::warm` returns one, and `closesInSeconds` is absent for an untimed view.
- Every parked service is frozen through `ServiceHost::suspend` (default: nothing), a keep-playing one paused for another service included, and one whose close failed.
- `release_oldest` and the cap take a view in a sign-in or download (`ServiceHost::busy`, or a page off the service's own site) only when no other can go. A close that keeps failing no longer stands in front of the others. `MAX_WARM_SETTING` names the settings cap. Not compiled.

## 0.2.1
- A service remembers a place only on its home page's own site or on a title page, so an unfinished sign-in on another host is never reopened without its query (Google answered 400). Places saved earlier are filtered the same way at startup. Not compiled.

## 0.2.0

- **Breaking:** `Service` and `ServiceInfo` have an `icon` field. `user_agent_mac` moved from each service to `Defaults`, where `{safari}` stands for the installed version. `Registry` has `groups`, and `@name` in `allow` stands for a group's domains.
- `Hub::off_list` and `Hub::restore_off_list` let the host keep the hosts seen off a service's allow-list across restarts.
- Not compiled.

## 0.1.1

- **Fixed:** a service that opens in the browser accepted a target off its allow-list. Not compiled. (RightKit audit r12 V14)

## 0.1.0

- New crate. Registry validation, the service lifecycle model and its tests, moved from a host. Not compiled.

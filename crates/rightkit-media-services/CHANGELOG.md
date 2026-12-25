# Changelog

## 0.2.1
- A parked service is frozen: `ServiceHost::suspend` (default: nothing), never asked of a keep-playing service. **Breaking:** `warmSeconds` absent or `null` is now no time limit (was 120 s); `Defaults::warm_seconds` is an `Option`, `Service::warm` returns one, and `closesInSeconds` is absent for an untimed view. `Hub::release_oldest` for a host short of memory; `MAX_WARM_SETTING` names the settings cap. Not compiled.
- A service remembers a place only on its home page's own site or on a title page, so an unfinished sign-in on another host is never reopened without its query (Google answered 400). Places saved earlier are filtered the same way at startup. Not compiled.

## 0.2.0

- **Breaking:** `Service` and `ServiceInfo` have an `icon` field. `user_agent_mac` moved from each service to `Defaults`, where `{safari}` stands for the installed version. `Registry` has `groups`, and `@name` in `allow` stands for a group's domains.
- `Hub::off_list` and `Hub::restore_off_list` let the host keep the hosts seen off a service's allow-list across restarts.
- Not compiled.

## 0.1.1

- **Fixed:** a service that opens in the browser accepted a target off its allow-list. Not compiled. (RightKit audit r12 V14)

## 0.1.0

- New crate. Registry validation, the service lifecycle model and its tests, moved from a host. Not compiled.

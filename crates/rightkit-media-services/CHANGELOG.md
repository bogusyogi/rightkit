# Changelog

## 0.2.0

- **Breaking:** `Service` and `ServiceInfo` have an `icon` field. `user_agent_mac` moved from each service to `Defaults`, where `{safari}` stands for the installed version. `Registry` has `groups`, and `@name` in `allow` stands for a group's domains.
- `Hub::off_list` and `Hub::restore_off_list` let the host keep the hosts seen off a service's allow-list across restarts.
- Not compiled.

## 0.1.1

- **Fixed:** a service that opens in the browser accepted a target off its allow-list. Not compiled. (RightKit audit r12 V14)

## 0.1.0

- New crate. Registry validation, the service lifecycle model and its tests, moved from a host. Not compiled.

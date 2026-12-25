# rightkit-content-views

Remote pages shown as children of a Tauri window. `ContentViews` creates, places, shows, hides and closes one view per key,
each with its own profile, and clears a profile's stored data. The page gets no IPC, no downloads and no DevTools.
Device permissions are refused without a prompt. A pause request holds until the view is shown again. On macOS, frames inside an allowed page may come from other sites, and the main page is judged only once it arrives: a refused one's first request has been sent, with that slot's cookies, before the view closes.

The application supplies the parent window, the label prefixes, the popup cap (`ViewsConfig`), the rule for which URLs may
load (`ViewSpec::allow`), whether a refusal blocks or is only reported (`OriginPolicy`), the profile folder, the user agent and
the popup title. Views and popups follow the same rule. `about:` is exempt, a `blob:` page is judged by the origin that made
it, and `data:` has no exemption.

`store_id` derives the macOS data store id of a profile key. Its derivation must not change: a different id is an empty
profile. It is not `rightkit_tauri_shell::ContentProfile::store_identifier`, which yields other bytes.

The caller serialises lifecycle calls, and creates views from async commands (a synchronous Tauri command deadlocks on
Windows).

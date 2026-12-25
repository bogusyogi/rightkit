# rightkit-content-views

Remote pages shown as children of a Tauri window. `ContentViews` creates, places, shows, hides and closes one view per key,
each with its own profile, and clears a profile's stored data. The page gets no app capability, no downloads and no DevTools; Tauri still registers its own scripts (`isTauri`, `__TAURI_INTERNALS__`) in every view and popup.
Device permissions are refused without a prompt. A pause request holds until the view is shown again. On macOS, frames inside an allowed page may come from other sites, and the main page is judged only once it arrives: a refused one's first request has been sent, with that slot's cookies, before the view closes.

The application supplies the parent window, the label prefixes, the popup cap (`ViewsConfig`), the rule for which URLs may
load (`ViewSpec::allow`), whether a refusal blocks or is only reported (`OriginPolicy`), the profile folder, the user agent and
the popup title. Views and popups follow the same rule. `about:` is exempt, a `blob:` page is judged by the origin that made
it, and `data:` has no exemption.

`store_id` derives the macOS data store id of a profile key. Its derivation must not change: a different id is an empty
profile. It is not `rightkit_tauri_shell::ContentProfile::store_identifier`, which yields other bytes.

`suspend` parks a view that was left. It is silenced first, then hidden and paused, and its document is kept for the next
`show`.

- **Windows:** muted and frozen (`TrySuspend`), so its scripts and timers stop. With a popup open (a sign-in half way) it
  is frozen when the popup closes. A refused freeze is tried again after growing gaps; after the last one
  `ViewHooks::on_still_running` is called and the view stays muted.
- **macOS:** all media playback of the view is suspended (macOS 12 and later), and the view asks to be suspended when out
  of its window (macOS 14). WebKit has no call that freezes a hidden view: **its scripts, timers and network requests keep
  running**, slowed as far as the engine slows hidden views.
- **Elsewhere:** hidden and paused only.

A view whose page process dies while out of sight is closed and `ViewHooks::on_gone` is called; the next `create` makes it
anew. Windows is watched by this crate. On macOS pass the label from `tauri::Builder::on_web_content_process_terminate` to
`ContentViews::process_gone`. `popup_open` tells a host which parked view is signing in.

`ViewSpec::background` gives the colour under the page until it paints, one per scheme; a page that declares no background
is given the browser's white once it is parsed.

The caller serialises lifecycle calls, and creates views from async commands (a synchronous Tauri command deadlocks on
Windows).

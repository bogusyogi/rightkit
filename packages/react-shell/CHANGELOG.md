# Changelog
## 0.9.9
- Changed: the title bar is 40px high, was 52px (`--rk-titlebar-height`, also in the desk layout, whose tabs keep the usual 8px above them). An app that sets the variable to 52px or draws 52px itself should drop that; on macOS move the traffic lights up with it, to an inset of about 16.75.
- Added: class `rk-clear-caption` for an app's own full-window layer, which covered minimise, maximise and close (Windows, Linux).
- Fixed: a refused minimise, maximise or close was lost. It is now a console error, or goes to the window adapter's `onRefused`.
- Added: the maximize button shows the restore icon while the window is maximized, when the window adapter has `isMaximized` (`@rightkit/tauri-shell` 0.1.9 on rightkit-tauri-shell 0.10.10). `maximized` still decides when passed.
## 0.9.8

- Changed: the keyboard focus ring is 1px instead of 2px, still a light tint of the theme's accent (35% light, 50% dark). One width for all, `--rk-focus-width`; high contrast keeps 2px.
- Added: class `rk-focusable` gives an app's own control the same ring; `--rk-focus-offset` moves it.

## 0.9.7

- Fixed (Windows, Linux): an open overlay or menu covered minimise, maximise and close, so a click on them did nothing or only closed the overlay. The corner of the window buttons is now left out of `.rk-overlay` and `.rk-menu-scrim`. An app that moved its overlay below the title bar for this can drop that.

## 0.9.6

- Needs `@rightkit/theme` ^0.4.0 (was ^0.3.6). This package never used what 0.4.0 removed (`wordmark.css`, `fonts/`); an app that imports either must draw its wordmark itself.
- `useHashTarget` runs `watchHashTarget` (module level, same behaviour), now tested. Not run.
- `cssVar(name, fallback)`: a CSS custom property's value on the document root. `showStartFailure` is exported from the root entry. Additive. Written, not compiled.
- `useHashTarget(hash, run)` (`./headless`): runs on mount while the hash matches and on each change to it. `isThemeChoice(value)`: a stored value is a theme choice. Rules moved from a host app; additive. Written, not compiled.
- `useContextMenu` returns `reopen(context)`: opens again where the menu last opened, for a second step such as a confirmation. Moved from a host app; additive. Written, not compiled.
- `useStoredThemeChoice(store)` (`./react`): a picker reads the stored choice instead of mirroring it. Moved from a host app; additive. Written, not compiled.

## 0.9.5

- `bootstrapWindows({ failureMessage })` (`./react`): a start that throws writes the host's words into the mount element as an alert and throws the error on. `navLabel(groups, id, fallback)`: the label of a destination, for a page title. Moved from RightPass; additive. Written, not compiled.
- `ToastViewport`: the `renderRow` context has `act()`, which runs the toast's action once and dismisses the row, and does nothing while the row is leaving. Moved from a host app; additive. Written, not compiled.

## 0.9.4
- Written, not compiled. `Popover` and `ContextMenu` take `isolateClicks`: clicks in the panel stop at the panel, so they do not reach the React handlers of the element that opened it. Default false; additive.
- `./headless`: `ignoreHeldEnter`, the key handler of a button that asks to be clicked again to confirm. Moved from a host app; additive. Written, not compiled.
- `./headless`: `catalogHasNoMatch`. Additive. Not compiled.
- Fix: a forked conversation never takes the id of a removed one, and a row whose parent was removed is still listed. Written, not compiled.

- `./headless`: `useHubSection`, `useHubMode`, `useStateCues` and `useConversationList` with `arrangeList` and `needsYouCount`; `./react`: `useCanvasAnimation`. Moved from an app; additive. Written, not compiled.
- `dictationCueFor`, `dictationErrorRules` (`./headless`) and `useFeatureReelPlayback` `regionProps`. Moved from a host app; additive. (bogusyogi/heardright#349)
- `runWhenIdle`. Additive.
- `readKept` and `writeKept`: a string kept in the webview across reloads, stored as written. Moved from an app. Additive.
- `data-theme="light"` and `data-theme="dark"` now set the mode tokens on any element, not only on the root, so a subtree (for example an onboarding root with `theme="light"`) draws in its own mode, scrollbars and native controls included. The app's brand stays. (bogusyogi/rightkit#2013)
- `collapseList` (`./react`): the part of a list shown while collapsed past a limit; the row itself is the host's. `useLoadedListState` (a `useLoadedList` that reports a failed load) and `filterNames` (`./headless`). Moved from HeardRight; additive. (bogusyogi/heardright#349)

Additive.
- `shell.css`: `data-theme="light"` or `data-theme="dark"` on any element now applies that theme's colour tokens to its subtree, not only on `:root`. An app can keep one screen light without forcing the document theme. Brand, radius, font and motion tokens are not reset on the subtree.

## 0.9.2

- `useHubSettings`, `useHubNavigation`, `playStateCue`, `createThemeAliases`, `markThemeMode`, `applyFontChoice` and headless `useTabList`. Moved from HeardRight; additive. (bogusyogi/heardright#349)

## 0.9.1

No export or signature changes.

- The sidebar list's scrollbar is on the window's edge, no longer between the list and the page, so the selected row joins the page while the list scrolls. It takes the theme's scrollbar colour; with none set, macOS drew it near white.
- `NavList` sets `--rk-nav-gutter` to the width the bar takes, and the rows keep their place under the search box.

## 0.9.0

Additive; no existing export or signature changes, and an app that sets none of the new props renders as before. Built, typechecked and screenshotted in Chromium (light and dark) through CodeRight's desktop app.

- Desk layout: `AppShell` `variant="desk"` (or the class `rk-shell--desk` on `AppFrame`) is the suite desktop look from the 2026-12-13 mockup. A 52px fused title bar, a 238px sidebar, the content plane as an inset sheet with a 14px radius and a hairline outline, 36px sidebar rows whose selected row fuses into the plane, and a page tab that covers the plane's outline where they meet. Tokens: `--rk-desk-gutter`, `--rk-desk-outline`, `--rk-item-active-icon` (the selected row's icon colour, default the accent).
- `AppShell` `sidebarHeader` (rendered in `.rk-side__head` above the search) and `sidebarFooter` (rendered in `.rk-side__footer` in place of the brand footer): where an app puts its wordmark, its new-item action, and its footer links and settings button.
- `NavItem.description`: a second line under the label (`.rk-item__desc`). `filterNavGroups` also matches it.
- Conversation blocks (`./react`, classes `rk-chat*`, `rk-worked*`, `rk-change-card*`, `rk-composer*`, `rk-meta-chip`, `rk-send`). `ChatColumn` is the measured column. `ChatDay` is a day separator. `ChatBubble` is the user's turn. `WorkedFor` folds finished work behind "Worked for …". `ChangeCard` shows "N files changed" with added and removed counts. `ComposerShell` is the pill composer with meta, leading, trailing and top slots. `MetaChip` is a quiet chip for that row, and `SendButton` the round send. Each block has structural rules in `shell.structure.css` and the desk look in `shell.visual.css`. Forced-colours mode draws outlines.

## 0.8.1

Fixes to 0.8.0's `FusedTabs`; no export or signature changes.

- A disabled tab never starts a reorder. Before, a pointer down on its own `trailing` slot (or any part of it outside the disabled button) began a drag and could move it.
- The active tab keeps the configured `--rk-fused-tab-min-width` as its floor. `min(160px, 30%)` replaced it, so a narrow strip could shrink the active tab below the minimum every other tab keeps.

## 0.8.0

Additive; no existing export, signature or behaviour changes. Typechecked and `check:css` clean in a Linux container; not run in a browser.

- `FusedTitlebar`, `PageTab`, `FusedTabs`, `FusedCurves` (`react/fused-titlebar.tsx`, `./react`; styles in `shell.structure.css` / `shell.visual.css` / `shell.css`, classes `rk-fused*`): the fused title bar, the signature layout of the Right suite (design decision: Adrian and the designer, for Pulse/Prana, CodeRight, HeardRight, ViewRight). The sidebar header carries the app's identity; the page title is a sheet in the body's colour that grows out of the body into the title bar through two concave corners; the selected sidebar row (`.rk-item.is-active`, unchanged) flows into the same surface; contextual actions sit on the right. Each app keeps its own accent, icons and personality through `--rk-brand` / `--rk-accent`; only the silhouette is shared. Semibold, sentence-case type; reduced motion honoured; `data-rk-motion="full"` opts back in.
  - `PageTab` is one page title: an `h1` (`level`), not a tab: no tab role, no close button, no focus stop, no reorder. `FusedTabs` is the multi-tab form lifted from ViewRight's `TabStrip` / `TabFuseCurves` (rightkit#1060): `tablist` / `tab` roles, roving tabindex with arrow keys, Home/End, Delete, Alt+Shift+Arrow, pointer-event drag reorder (not HTML5 drag and drop, which a Tauri window with file drop enabled disables on Windows), middle-click close, unsaved marker, overflow arrows and edge fades. It takes the existing `TabItem` and is controlled and document-agnostic: ViewRight's document logic, icons and menus come in through props.
  - Platform: every non-interactive element carries `data-tauri-drag-region`, so the window drags from the header, the title and the free space. macOS reserves `--rk-lights-width` for the traffic lights; Windows/Linux draw the caption buttons from `windowControls`, or reserve room for three when none are given.
  - `flush` (default true) squares the body's top-left corner and drops the first sheet's left curve where the sheet meets the sidebar edge; `actionsPlacement="sheet"` puts the actions inside the page sheet. Both are open to the designer's review.

## 0.7.10

Additive; no existing export, signature or behaviour changes. New module imports only `react` (in `./headless`).

- `useForcedTheme(store, choice, hooks?)`, `ForcedThemeHooks` (`forced-theme.ts`): applies `choice` through the theme store while the component is mounted and applies the store's own choice again on unmount; the saved choice is not changed. A save while mounted is re-forced on the next microtask. `hooks.onForce` / `hooks.onRestore` run after each apply, for an app that paints more than `data-theme`.

## 0.7.9

Additive. Moved from HeardRight; no existing export, signature or behaviour changes. New modules import only `react` (headless-safe, in `./headless`), except `bootstrapWindows`, which imports `react-dom/client` (in `./react` only).

- `createFieldStore(initial?)`, `useField(store)`, `FieldStore` (`field-store.ts`): a shared string value over `useSyncExternalStore`, for a title-bar search field and the page under it.
- `humanizeError(message, rules, { fallback })` and `createErrorHumanizer(rules, { fallback })`, `ErrorRule` (`humanize-error.ts`): a first-match rule table (substring, prefix or pattern; show the message, strip a prefix, or replace) from raw error strings to user wording. Rules and wording are inputs.
- `useFeatureReelFrame({ count, advancing, intervalMs })`, `preloadImagesWhenIdle(urls, options?)` and `useFeatureReelPreload(urls, options?)` (`feature-reel.ts`): the frame index with its auto-advance timer, and idle-time image preloading.
- `formatMenuBarClock(date, options?)` and `formatTaskbarClock(date, options?)`, `ClockFormatOptions` (`splash.ts`): the menu-bar and taskbar clock text of a splash mock; locale and 12/24 hour are options (default `en-US`, 12 hour).
- `usePaletteFocusRestore({ paletteSelector?, restore?, focusPage? })` (`palette-focus-restore.ts`): returns focus to the last element focused outside the palette, or to the page heading, after the palette unmounts with focus on the body.
- `useStartupRead`, `useWindowCustomEvent`, `useHubSetupGate`, `useThemeChoiceSave` (`hub-boot.ts`): a read-once settings load, a `CustomEvent` listener, the first-run/acceptance gate (show-window and background-work callbacks, ready dataset flag) and a theme picker's persist-then-apply handler. Reads, wording and side effects are inputs.
- `buildCatalogView`, `useCatalogView` and `useLoadedList` (`catalog-view.ts`): searchable, categorised catalog view-model (excluded categories, featured slice, grouping in first-seen order) and a list loaded while enabled.
- `bootstrapWindows({ views, nativeViews, hub, before, ... })`, `WindowView` (`react/bootstrap.tsx`, `./react`): picks the window kind from a query parameter, returns without mounting for native kinds, else mounts the named view or the hub, optionally in `StrictMode`.
- `TabItem.buttonClassName` and `TabItem.dataAttributes`, and `TabStrip` props `tabId` and `tabButtonData`: a class and `data-*` attributes on the tab button, and a resolver for the button `id`. With `scrollArrows={false}` (existing) the strip draws no arrows. Defaults are unchanged.

## 0.7.8

Additive; no existing export changes.

- `Listbox focusOwner="input"` keeps focus in an external text input (completion lists); `Popover keepFocusOnPress`; Listbox forwards dismissOnScroll, dismissOnResize and returnFocus.

## 0.7.7

Additive; no existing export changes.

- `nativeShortcutFromEvent(event, options)` (`shortcuts.ts`, root export): formats a modified physical key as a native-binding shortcut independent of the character typed (`ctrl+alt+shift+meta` order, arrows as `left`/`right`/`up`/`down`, Enter as `return`, letters, digits and punctuation by physical `event.code`). `options.alt` (`"alt"` or `"opt"`), `options.meta` (`"meta"`, `"cmd"` or `null` to reject Meta chords, as Windows clipboard bindings need) and `options.backspace` (`"backspace"` or `"delete"`, the persisted spelling of the physical key) are the host's choices. A key with no modifier returns `null`.
- `useNativeShortcutCapture({ active, onRecord, onCancel, alt, meta, backspace })` (`react` entry): while `active`, takes window key presses for a native binding. Escape cancels. A newer recorder takes over from an older one on the same window, and the previous one gets `onCancel`. The caller owns the recording state. Replaces the four hand-written recorders in Pulse's Hub (their formatter and listeners).
- This code was in the tree since the Dell snapshot but in no release; 0.7.6 does not contain it. Written from the reviewed design; not built, not run in a browser.

## 0.7.6

Additive. Moved from HeardRight; no existing export changes. Imports only `react` (headless-safe).

- `useFeatureReelPlayback(labels)` and the pure playback functions (`feature-reel.ts`, root and `./headless`): carousel auto-advance, hover and focus pauses, reduced-motion start and change, and the play/pause control state. The control wording is the `labels` input (`pause`, `resume`).
- `useSplashClock`, `splashMessageForWait`, `useSplashStall`, `useSplashWallpaper`, `useTickingValue` (`splash.ts`, root and `./headless`): the launch splash's wait clock, staged status line, stall detection with a recovery-action runner, a value read once and a ticking value. The status reader, thresholds, stage messages and the actions behind the buttons are inputs.
- `useHashRoute` (`hash-route.ts`, root and `./headless`): a tab that follows `location.hash` both ways, plus one overlay hash with focus restore. The tab table, overlay hash and side effects are inputs.
- `focusPageDestination` and `focusConnectedOrPageDestination` (`focus-page.ts`, root and `./headless`): focus the destination heading after a page switch, polling while a lazy page mounts; restore focus to a still-connected launcher. The page attribute, heading selector and poll window are options.

## 0.7.5

- Added `playTone(spec, volumePercent?)` and the `ToneSpec` type (root and `./headless`): one short synthesized Web Audio tone (`frequency`, `duration`, optional `type`), with a soft attack and release, volume 0 to 100 as linear gain 0 to 0.5, and no throw when audio is unavailable. The app keeps its cue table and its state-to-cue mapping. Moved from `@rightkit/dictation-ui` (`lib/sounds`).

- Textarea accepts `unstyled` for caller-owned presentation. The native element, ref, event handlers and optional auto-grow remain available.

## 0.7.4

Additive. Existing props, defaults and markup are unchanged.

- `CaptionControls` takes `buttons?: { minimize?: boolean; maximize?: boolean }` (type `CaptionButtons`); `Titlebar` and `AppShell` take the same object as `captionButtons`. `false` leaves that button out of the markup, for a window that cannot be minimised or maximised. Close is always drawn. Default: all three, as before. Apps hid the buttons with CSS (`display: none !important` on a class or on `:nth-child(2)`); those rules can go once the option is passed.
- `systemPrefersDark` is now `@rightkit/theme`'s `prefersDark` (same result: `false` without `window` or `matchMedia`). `themeBootScript(options)` builds its text with `@rightkit/theme`'s `themeBootScript`, so there is one implementation; the script text is unchanged. New dependency: `@rightkit/theme`.

## 0.7.3 — issue sweep (2026-11-03)

- Removed (Adrian, 2026-11-03: end-to-end tests only; a built harness page on a dev server is not end to end): the real-browser tests against a harness page, their harness, `vitest.config.ts`, `test-fixtures/`, the `pretest` and `test` scripts and the devDependencies `@rightkit/qa-chrome`, `vite` and `vitest`. Nothing shipped changes.

Additive. Existing props, defaults and markup are unchanged; new behaviour is opt-in. Not compiled in this change; the owner chat runs the gate.

- `ModalShell` `width` accepts a number (pixels) or any CSS length string such as `"32rem"` or `"min(90vw, 40rem)"`; the default stays 440 (#755). `useShortcuts` works without a `ShellProvider`: outside one, the shortcuts run on a page-wide registry that listens on `window` while any component uses it; inside one they join the shell's registry as before (#755). The issue's donor "contract fixtures" are not added: they conflict with the standing decision of no unit tests and no dummy data.
- Select: ref, `data-*`, `tabIndex`, `id`, `name`, focus and blur passthrough, `aria-*` passthrough, option groups (`SelectGroup`), `aria-invalid` (#985, #1002, #729).
- Textarea: `autoGrow`, `aria-*` and `data-*` passthrough (#729).
- `DescriptionList` and `KeyValue`, dense and inline variants (#996).
- `ProgressBar` indeterminate when `value` is omitted, with `aria-busy` and reduced-motion safe (#997).
- Card: `title`, `data-*`, `media` slot, `current` (`aria-current`), header button via `header`, `onHeaderClick`, `headerLabel` (#1001, #1075, #1031).
- Notice: `onClick` makes the whole notice one button (#1031).
- `Radio` and `RadioGroup` with per-option description, fieldset and legend (#1073).
- `TextBlock` with raw, caption and digest variants and a focusable scroll region (#1074).
- `Toolbar`, `FormStack`, `Fieldset`, `Hint`, `SectionTitle`, `Kicker`, and Field `error` with `role=alert` tied to `aria-describedby` (#1076).
- Checkbox: `id`, `aria-label`, `aria-labelledby`, `labelPosition` (#1111).
- Slider: `onChangeStart`, `onChangeEnd`, `onChangeCancel` (Escape restores), `settleMs`, `id` and `data-*` (#1153).
- Button `plain` variant; hover and press washes for Button, IconButton, segment and checked switch (#865, #866).
- Tokens: `--rk-item-transition`, `--rk-stage`, success, warning, star and motion tokens (#1000, #1016, #987); `.rk-scroll` and `.rk-scroll--gutter` themed thin scrollbar (#863).
- Icon: shared base set of 37 Lucide glyphs with `glyphs` app extension (#984).
- MediaTile: fixed-aspect poster, hover or focus muted preview, badge and corner slots (#1011).
- Listbox, ListboxGroup, ListboxOption over Popover and `useListNavigation` (#1003).
- Tooltip: `role=tooltip` tied by `aria-describedby`, Escape and pointer-leave dismiss (#1108).
- `useDeferred` and `Spinner`; SkeletonRows `delayMs` (#1109, #1061 related).
- LiveRegion and `useAnnounce` (#1110).
- AppShell: `sidebarResizable.maxViewport` (#983); `sidebarRail` slot and `RailButton` (#1087); `planeBar` and `planeBarRef` (#1104); `titleRef` and `titleFill` (#1112).
- PageShell side column: `side`, `sideWidth`, `sideLabel` (#998).
- `useResizeHandle` and controlled `SidebarResizer` with no storage (#1107).
- `DragRegion` and `dragRegionProps` (#1112).
- `RetainedHost`, `useRetainedSlot`, `RetainedSlot` for state that survives geometry changes (#1151).
- `os-windows` platform font stacks and `font-size-adjust` (#999).
- `TabStrip`, `TabItem` with roving focus, close, dirty marker, overflow arrows and drag reorder (#1060).
- `ColorGrid`, `ColorSwatch`; Popover and ContextMenu `takeFocus` (#1061).
- Popover `dismissOnScroll` and `dismissOnResize`, both default true (#1062).
- `useEscapeOwner`, `pushEscapeOwner`, `isTopEscapeOwner`, priority-ordered stack (#1113).
- ModalShell and Dialog `inertBackground`, on by default for non-dismissible dialogs, with ref-counted restore (#1152).
- ModalShell and Popover `returnFocus` with a connected-element fallback; needs `@rightkit/platform-ui` >=0.4.1 (#1154).

## 0.7.2 — unpublished staging

Additive. No existing markup, class or CSS value changes.

- `Table`, `TableCaption`, `TableHead`, `TableBody`, `TableRow`, `TableHeaderCell`, `TableCell` and `TableMessage` (`@rightkit/react-shell/react`): native table elements with shell tokens. Sortable headers (`sort`, `onSort`: `aria-sort` and a real button), `align`, `numeric`, `rowHeader`, `dense`, `pending` (`aria-busy`), activatable rows (`onActivate`: Tab stop, click, Enter, Space; inner controls keep their own events), `selected`, `disabled`, `error`, and `TableMessage` for empty, pending and error rows. No animation, so reduced motion has nothing to disable; `forced-colors` outlines the selected row. Rules are in `shell.visual.css` and `shell.css` (`.rk-table*`); `shell.structure.css` is unchanged. Replaces app-owned raw `<table>` markup (MailRight settings log, runtime health and attachment sheet preview).
- Docs: the README additions heading read "0.6.9, unreleased" and now reads 0.7.0 (it lists the 0.7.0 additions).

## 0.7.1 (2026-10-19)

- Repairs shortcut and hover behavior.

## 0.7.0 (2026-10-17)

Additive, shipped in 0.7.0. Defaults render the same markup and CSS values as 0.6.8, except where noted.

- `ErrorBoundary resetKey`; `ShortcutHelp slots` and `renderGroup`; `ContextMenu anchor` and `placement` (`x`/`y` now optional); new `Popover` (anchored panel, dismissal ignores its opener); `FuseCurves side="left"` (mirrored two-corner form).
- `AppearanceMenu presets`, `preset`, `onPresetChange`, `fonts`, `font`, `onFontChange` (swatches and font faces in the menu); `applyBodyFont` sets `--rk-font-body`, consumed by `.rk-shell`. Tokens `--rk-wash-hover`, `--rk-wash-press` (hover and press washes for item, seg, pill, toggle and checkbox) and `--rk-line-2` (hairline).
- `installHoverGuard()` sets `data-rk-pointer` so the washes apply only while the pointer is over the window (WebView2 stale `:hover`).
- `createThemeStore`, `applyStoredThemeSync` and `themeBootScript` take `darkRemovesAttribute` (dark removes `data-theme`).
- `ModalShell`/`Dialog`/`ActionDialog`: `escape={false}` leaves Escape to the content; `dismissible` (boolean or function) vetoes Escape and backdrop dismissal before the exit animation starts. `PromptDialog secret` masks the value.
- `ToastViewport`: `placement="top-end"` (`--rk-toast-top-end-offset`, `--rk-toast-end-offset`), `dedupe="newest"`, `maxVisible` (default 4). `ShellProvider toastOptions` passes both.
- `CommandPalette` controlled props (`query`, `onQueryChange`, `activeIndex`, `onActiveChange`, `onRun`), `groupOrder`, `renderRow`, `scopeLabel`; `Command.kind` (type chip) and `Command.sublabel`; PageUp, PageDown, Home and End move the highlight.
- `Card onClick`, `label`, `flush`, `selected`; `Skeleton`, `SkeletonRows`; `Checkbox`, `Select`, `Slider`, `Notice`, `ProgressBar`.
- `ShortcutRecorder` (records a chord with `chordFromEvent`); `usePersistedState`.
- `createShortcutRegistry`: pseudo-keys `digit` and `arrow` (for example `mod+digit`); Alt and AltGr chords use the physical key for punctuation too; `conflicts()` returns `kind: "exact" | "prefix"` (a one-press chord that starts a sequence); `list()` returns `unassigned`; `suspend()`, `resume()`, `isSuspended()`.
- `AppShell sidebarResizable` (drag and arrow-key handle, optional `storageKey`) and `onSidebarWidthChange`; `ShellLabels.resizeSidebar`.
- `NavList`: `itemProps` (drop-target handlers, classes), `itemCheck` (checkbox rows), `collapsedGroups`, `onToggleGroup`, `renderTwisty` (collapsible groups); `NavItem.ariaLabel`.

- Fix (0.6.6): `CommandPalette` runs the chosen command once. A second Enter (or click) during the exit animation used to schedule the command again; now the palette ignores Enter, arrow keys and clicks once a command has committed or while it is closing, until it is reopened. Apps that had a once-per-open guard in their adapter can drop it. `e2e/options.e2e.test.ts` pins it in Chrome.
- Additive (0.6.5): `applyStoredThemeSync(options)` applies the stored theme synchronously before first render, and `themeBootScript(options)` returns an inline `<head>` script doing the same before any bundle loads (needs a CSP hash or nonce). Both use the theme store's storage key, choices, system resolution and `data-theme` rules and never throw. `createThemeStore`'s apply now skips writing a `data-theme` the root already has (when the root offers `getAttribute`), so the provider does not flip a boot-applied theme. Fixes the light flash on restart with a saved dark theme.
- Fix (0.6.5): after a `data-theme` switch, WebKit (WKWebView) could leave shell text that only inherited `color` stale, for example the titlebar title staying the light ink while the root and plane were already dark. `shell.visual.css` / `shell.css` now give the text elements (`.rk-top`, `.rk-top__title`, `.rk-side`, `.rk-plane`, `.rk-nav`, `.rk-item__label`, `.rk-brand-foot`, the page band, scroll and heading, `.rk-field label`, modal title and label, palette label, toast message) an explicit `color: var(--rk-ink)` in one `:where()` rule, so a custom-property change restyles them directly. Zero specificity: a host rule or any shell rule on the same element still wins. No JavaScript change; apps whose own headers inherit ink should set `color: var(--rk-ink)` on them too. `e2e/cascade.e2e.test.ts` asserts the computed colours after a switch (Chrome; the harness has no WebKit project).
- Renamed from @rightkit/app-shell; @rightkit/app-shell@0.6.2 remains published under the old name.
- Shortcut labels take the platform from `ShellProvider`. `ContextMenu` drew its `Kbd` for the host browser even inside a provider given another `platform`; `JumpTo`, `PaletteTrigger`, `CommandPalette` (without a registry), `Titlebar`, `AppFrame` and the `AppShell` layout fell back to host detection the same way when not given their own `platform` prop. Order is now: the component's `platform` prop, then the provider's platform, then host detection (the provider's own default, and the fallback outside a provider).

## 0.6.8

Additive (#291). Without the new props the markup, classes and CSS values are those of 0.6.7.

- Toast placement: `ToastViewport placement` and `ShellProvider toastPlacement`, `"bottom-center"` (default) or `"top-center"`. `top-center` adds `data-placement="top-center"` to the live region. New type `ToastPlacement`.
- Token `--rk-toast-top-offset` (default `16px`) is the top-center distance from the top edge; `--rk-toast-offset` still moves only the bottom edge. Top-center rows enter from above (`rk-toast-in-top`). `shell.structure.css`, `shell.visual.css` and the generated `shell.css` carry the rules.
- CutRight can drop its `.rk-toasts` override: `toastPlacement="top-center"` plus `--rk-toast-top-offset: calc(var(--rk-titlebar-height) + 12px)`.

## 0.6.7

Additive (#174). Defaults render the same markup and CSS values as 0.6.6.

- `Titlebar` options: `captionButtonClasses` (extra class per caption button), `captionTitles` (tooltip per button, or `false`; `aria-label` keeps the label), `blurCaptionOnClick` (default true; false keeps focus on the button), and `as` (root element type, default `"header"`). `CaptionControls` takes `buttonClasses`, `titles` and `blurOnClick`. New types `CaptionButtonClasses`, `CaptionTitles`; `blurThen` is now exported.
- Tokens `--rk-caption-cursor` (default `default`), `--rk-caption-outline` (default `2px solid var(--rk-focus)`) and `--rk-caption-outline-offset` (default `-2px`) on `.rk-caption__btn`. `shell.visual.css` and the generated `shell.css` carry them.
- No `color-scheme` opt-out was added: no shell stylesheet or component sets `color-scheme` in this version, so there is nothing to opt out of.

## 0.6.4

Additive. Defaults equal 0.6.3; nothing changes for an app that sets none of the new options. Peer range raised (see below).

- New entry `@rightkit/app-shell/headless` (imports only `react`): `useToggle({ checked, onChange, label, disabled })` returns switch props (`role`, `aria-checked`, `aria-label`, `aria-disabled`, `tabIndex`, `onClick`, `onKeyDown` for Space and Enter). `useSegmentedControl({ value, options, onChange, label?, disabled?, mode? })` returns `groupProps` and `getOptionProps(value)`. `mode: "radio"` (default) is a radiogroup with roving tabindex, Arrow, Home and End keys and per-option `disabled`; `mode: "toggle"` is a set of `aria-pressed` buttons with Tab between them. No DOM, class or style.
- `Toggle` and `SegmentedControl`: optional `className` merged after the built-in class.
- `shell.css` / `shell.visual.css`: custom properties `--rk-toggle-width` (36px), `--rk-toggle-height` (22px), `--rk-toggle-knob` (18px), `--rk-toggle-travel` (14px) and `--rk-seg-gap` (2px), each defaulting to the previous fixed value. `shell.css` is regenerated-identical with the two source files.
- Peer `@rightkit/platform-ui` raised from `>=0.2.2 <1` to `>=0.2.8 <1`: the `ctrlormeta` chord (added in 0.6.3) is formatted by platform-ui 0.2.8. This supersedes the 0.6.3 note that the peer range was unchanged.

## 0.6.3

Additive. Defaults equal 0.6.2; a shortcut that sets none of the new options behaves as before.

- `createShortcutRegistry` / `ShortcutDef`: `allowComposing` and `allowDefaultPrevented` (both default `false`) let one shortcut fire during IME composition or after another handler prevented the event. Without an opt-in, nothing changes; the composing and prevented early return is kept for registries where no shortcut opts in.
- `ignoreExtraModifiers` (default `false`): the shortcut matches when modifiers its chord does not name are held. Named modifiers must still be held.
- Chord modifier `ctrlormeta` (also `CtrlOrMeta`): exactly one of Ctrl or Meta, on every platform (`ignoreExtraModifiers` also accepts both). It is distinct from `mod` in conflict detection. Display needs `@rightkit/platform-ui` 0.2.8 or later; the peer range is unchanged.

## 0.6.2

Added:
- `data-rk-motion="full"` (on the root, an ancestor or the element) opts the shell out of its `prefers-reduced-motion` handling. The default is unchanged: the reduce rule still applies everywhere the attribute is absent or has any other value, and the rule's specificity is unchanged (`:where()`). Documented in the README; the choice to opt out is the host's. `src/css.test.ts` pins the rule and `e2e/motion.e2e.test.ts` checks it in Chrome with the media feature emulated.

## 0.6.1

Stylesheet defects only. No component, prop or export is added or removed; `rankCommands`, `matchScore`, `rankItems` and `Rankable` are now re-exported from `@rightkit/platform-ui/headless` (0.2.2), where the implementation lives, with the same behaviour. The `@rightkit/platform-ui` peer range is now `>=0.2.2 <1` for that reason.

Fixed:
- `.rk-toasts` centred itself with `transform: translateX(-50%)`, which stacks with Tailwind 4's `-translate-x-1/2` (the `translate` property) and moved the stack half a width too far. It now uses `translate: var(--rk-toast-translate, -50% 0)`: same rendered position, no `transform`, and a host can set `--rk-toast-translate` (`0 0`, `none`) to take over. Pinned by `e2e/default-output.e2e.test.ts` (position equals the 0.5.1 transform centring; a host `translate` utility does not shift it).
- Rules that restyle a surface or control a host usually owns, and are not needed for the frame to function, moved from `shell.structure.css` to `shell.visual.css`: `.rk-modal { overflow: auto }`, `.rk-palette { overflow: hidden }`, `.rk-btn { display: inline-flex; align-items: center; justify-content: center }`, `.rk-btn:disabled { pointer-events: none }`. A structure-only host no longer gets them, and `shell.css` (structure then visual) computes the same styles; `src/css.test.ts` checks that no moved property is also set by another visual rule for the same class.

Unchanged: every default for `shell.css` users. The computed style and box of every element in the shell, palette, confirm dialog, menu and toast states (light and dark) are identical to 0.6.0, with one exception: the toast stack's own `transform` and `translate` (see above). `e2e/default-output.e2e.test.ts` leaves those two properties out of the stack's hash and pins its position separately.

## 0.6.0

Everything new is optional. With no new prop or import, DOM, attributes, classes, computed styles and timing match 0.5.1; this is pinned by `src/react/default-overlays.test.tsx`, `src/react/default-markup.test.tsx` and `e2e/default-output.e2e.test.ts` (computed style and box of every element in the shell, palette, confirm dialog, menu and toast states, light and dark).

Added:
- Stylesheets: `shell.layered.css` (the whole stylesheet inside `@layer rk`; the host declares the layer order, for Tailwind 4 `@layer theme, base, rk, components, utilities;`), `shell.structure.css` (position, z-index, layout, overflow, pointer-events, layout variables) and `shell.visual.css` (colour, type, radius, spacing, shadows, motion). `shell.css` stays unlayered and self-contained; it is now generated from the two (`pnpm run build:css`, `pnpm run check:css`).
- `ContextMenu`: `itemAs` (`"button"` renders `button[role=menuitem][disabled]`), `renderItem`, `showLead`, `scrimClassName`, `slots.scrim` and `slots.lead`, `autoFocus` (false keeps focus and selection in the page and drives the menu from the window), `initialHighlight` (`"none"`), `exitMs`, `exitClassName`, `onExitStart`. `useContextMenu` takes these as a third argument.
- `ModalShell` and `Dialog`: `overlayClassName`, `overlayStyle`, `slots.overlay`, `dismissOn` (`"click"`), `ariaLabel` (replaces `aria-labelledby`).
- `ActionDialog` and `DialogAction`: a titled dialog with any number of actions (label, `onClick`, `variant`, `className`, `autoFocus`, `disabled`) and an explicit `role`. `ConfirmDialog` is built on it and takes `role`.
- `CommandPalette`: `labels.inputAriaLabel`, `enterDelayMs`, `rank` and the exported `rankCommands`, `searchIcon`, `renderIcon`, `slots.icon`.
- `ToastViewport`: `renderGlyph`, `renderRow` (`ToastRowContext`), `rowClassName`, `exitClassName`, `exitMs`, `roles` (`ToastRoles`), `slots.glyph`; CSS variable `--rk-toast-width`.
- `ContextMenu` `keyboard="escape-only"`; IME guard on the window key handler; re-opening during an exit animation is a new menu (`useContextMenu` remounts per open); `ToastViewport` timers survive `exitMs` changes; `dismissOn="click"` guards both drag directions.
- CSS: `.rk-menu.is-closing` and `.rk-menu-scrim.is-closing` (used only when `exitMs > 0`).

Changed:
- The toast stack width rule reads `min(var(--rk-toast-width, 26rem), calc(100vw - 2rem))`; the default width is unchanged.
- The overlay button reset `:where(.rk-overlay, .rk-menu, .rk-toasts) button { font: inherit; color: inherit }` now lives in `shell.visual.css`, so it is inside the `rk` layer when the layered entry is used. In `shell.css` it behaves as before.
- Browser tests: `e2e/default-output.e2e.test.ts`, `e2e/options.e2e.test.ts` and `e2e/cascade.e2e.test.ts`; `src/css.test.ts` proves the split is lossless.

## 0.5.1

Added:
- Titlebar tokens: `--rk-top-bg` (bar background, default `--rk-chrome`), `--rk-top-border` (bottom border, default `none`, counted inside `--rk-titlebar-height`), `--rk-caption-hover-bg` (default `--rk-fill-2`), `--rk-caption-margin-start` (default `6px`), `--rk-caption-margin-end` (default `calc(-1 * var(--rk-titlebar-pad-end))`) and `--rk-top-end-gap` (default `--rk-titlebar-gap`). Derived defaults stay in the rules, not on `:root`, so dark mode still follows the surface.
- `captionGlyphs` on `Titlebar` (and `CaptionControls`): `{ minimize, maximize, restore, close }` ReactNodes replace the built-in SVGs. A glyph left out keeps its SVG.
- `maximized` on `Titlebar`: shows `captionGlyphs.restore` on the maximize button (falls back to `captionGlyphs.maximize`, then the square). The window adapter does not report window state, so the app passes it.
- `CaptionGlyphs` type export.

Changed:
- The end content of `Titlebar` is wrapped in `div.rk-top__end` (with `data-tauri-drag-region`) when `end` is given. It carries the `slots.end` class, which was previously accepted but never applied. Titlebars without `end` render the same markup as 0.5.0. With `end`, the wrapper is the only markup change; the default layout is pixel-identical.
- `slots.end` is now applied (see above).

## 0.5.0

Added:
- `keybindings` on `ShellProvider` (and `AppShell`'s `shell` prop) to rebind or disable the palette (`mod+k`), help (`?`) and sidebar (`mod+\`) chords. `false` disables a binding. Overrides the legacy `paletteChord` and `helpChord` props. `ShellContextValue.keybindings` exposes the resolved values; `resolveShellKeybindings` is exported for tests.
- `paletteWidth` on `ShellProvider` and `CommandPalette` (default 640). The palette sets its width inline.
- `className` and `slots` on `ModalShell`, `Dialog`, `ConfirmDialog`, `PromptDialog`, `ContextMenu`, `CommandPalette`, `ToastViewport`, `Titlebar` and `AppShell`. Slot regions are listed in the README.
- Titlebar and caption tokens: `--rk-titlebar-start-pad`, `--rk-titlebar-side-pad-end`, `--rk-titlebar-pad-end`, `--rk-titlebar-gap`, `--rk-caption-width`, `--rk-caption-close-bg`, `--rk-caption-close-ink`, `--rk-plane-radius`, `--rk-toast-offset` and `--rk-palette-width`. Defaults match the previous fixed values.
- Theme store options: `defaultChoice` (default `"system"`), `alwaysPaintDataTheme` (default `true`) and `systemMedia`. The store listens to the OS colour scheme itself and exposes `resolved()` and `dispose()`.
- Peer `@rightkit/platform-ui` `>=0.2.1` (headless exports). Optional peer `@tauri-apps/plugin-os` (`peerDependenciesMeta`).

Changed:
- `system` theme mode keeps `data-theme` set to the resolved `light` or `dark` value instead of removing it. Set `alwaysPaintDataTheme: false` for the previous behaviour. Stored `"system"` values are now honoured, and selecting the default removes the stored key.
- `floatingPanelStyle`, `createToastBus`, `defaultToastBus`, `toast`, `useFocusTrap`, `useModalDismiss` and `useLatest` now live in `@rightkit/platform-ui/headless`. app-shell re-exports them, so existing imports are unchanged.

## 0.4.1

- Republish with `dist/` present. 0.4.0 was published from an unbuilt tree and cannot be imported (exports point at ./dist/index.js); do not pin 0.4.0. `prepack` now builds.

## 0.4.0 — 2026-10-10

- Peer contract: declare `react-dom` (`>=18 <21`, matching the `react` range) as a peer dependency; `@rightkit/app-shell/react` imports it for the context-menu portal. Apps already install it alongside `react`.
- Test-only: the e2e harness imports `@rightkit/qa-chrome` directly; the devDependency moves from the `@rightkit/qa` facade.

## 0.2.1 — 2026-10-07

- Test-only: the real-browser e2e harness launches Chrome for Testing through `@rightkit/qa/chrome` (`RIGHTKIT_CHROME_FOR_TESTING` overrides; skips with install instructions when missing, never regular Chrome) and closes gracefully (CDP `Browser.close`, SIGTERM, SIGKILL last) with its temp profile removed. No runtime change.

## 0.2.0 — 2026-10-07

Breaking:
- Every suite token is now `--rk-*` (`--rk-ink`, `--rk-accent`, `--rk-plane`, ...). shell.css no longer defines unprefixed `:root` variables, so it cannot recolour an app that uses names like `--ink`. Apps that relied on the flat names can opt in with `@rightkit/app-shell/suite-aliases.css`.
- Wordmark font is `--rk-wordmark-font` (was `--rk-wordmark`).

Fixes:
- Primary/danger buttons inside the shell keep their own text colour: the shell's button reset is `:where(.rk-shell) button` (0,0,1), below every `.rk-btn--*` rule.

Added:
- `FuseCurves` works outside `.rk-item` and without shell.css (inline positioning, `fill` and `size` props; `--rk-fuse-fill`).

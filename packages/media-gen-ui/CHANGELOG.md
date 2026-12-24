# Changelog

## 0.4.0
- Removed (**breaking**): the dependencies `@rightkit/media-ui` and `tailwindcss`, which only the screens used.
- Changed (**breaking**): the screens belong to the host. Every view, panel and component (`views/*.tsx`, `views/panels/*.tsx`, `views/local/*.tsx`, `components/*`), all stylesheets (`./styles.css` is no longer exported) and the icons left the package and its exports. Logic, hooks and data stay. Written, not compiled.
- Added `lib/fal-consent.ts` (the upload refusal helpers, without the prompt that was in `components/FalUploadConfirm`) and subpath exports for the approval, character-lock, video-quality, rentals and template-swap logic. Written, not compiled.
- Fixed: one failed status check no longer marks a paid cloud job failed and stops polling (it stays active and polls on; a later check clears the error); a seed above 2^53 - 1 is refused instead of rounded; a glossary value keeps a later `:` or `=`; new `parseSpendCapUsd` keeps an empty cap field distinct from a typed 0 and refuses junk; the index exports `gen-params`, `engine-error`, the engine types, `spend-caps`, `generate-form` and `job-actions`, and drops the unused image and video workflow builders (**breaking**). Written, not compiled.

- Added `lib/job-actions.ts` and `lib/generate-form.ts`: retry resubmits the failed job's stored model and params, a retry of local images asks for upload consent (no dead end), resume and liveness rules move out of the views, and the image and video gates drop an approval once any setting it covered changes (`views/panels/approval-settings.ts`). Written, not compiled.
- Fixed: a cancel the provider did not confirm shows the job as held (`outcome_unknown`), not cancelled; retry reads the engine's status and sends only a failed or cancelled job (`job_not_retryable` otherwise), once at a time; a preflight run again after an approval uses the typed prompt, not the rendered one. Written, not compiled.
- Fixed: a retry or voice fallback of a failed job is refused until the job last sent for it fails or is cancelled; a Run that needs no typed prompt is refused while the same input is pending; a blocked studio panel no longer makes Retry do nothing; Retry of a local image job runs it locally. Written, not compiled.
- Fixed: a retry, a fallback and a Run repeating kept inputs share one line, so none sends while another's job is pending; a resubmission's `request_id` is made from the line's newest job, so a lost answer or a restart finds that job instead of paying again, and an unanswered Run is sent under the same id again; typing the same music or sound prompt again is a new Run. `RetryDeps.newRequestId` is gone. Written, not compiled.
- Fixed: a live or finished job handed back for a resubmission is refused when its kind, provider, model or prompt differ from what was asked, and a job the engine already had is listed from its own record, not from the new request. Written, not compiled.

## 0.3.0

- Fixed: a mask that was changed after "Use mask" still sent the earlier one. Any later stroke, clear or Invert now takes the saved mask back.
- Fixed: the progress of a motion render, a local image job and a model install arrives again: the engine's topics come over the shell's one engine channel (`listenEngineTopic`), not as Tauri events of their own.
- Three sentences no longer name the host app twice or show code.
- **Breaking**, security: an upload of local files to fal, and an avatar at an unpublished price, run through the host's `approveDraft`, which mints a one-time token for exactly those files or that request. The panels no longer send `confirm_fal_upload` or `confirm_unpublished_price`; both are gone from `GenerateRequest` and the avatar input, and `FAL_UPLOAD_CONFIRM_FIELD` is removed. Needs an engine on `rightkit-media-gen` 0.3.0.
- `ApprovalKind` has the kinds the engine asks for: `fal_upload`, `character_upload`, `avatar_twin`, `avatar_photo`, `avatar_prompt`, `voice_clone`. The host's `approveDraft` must take them, with `params`.
- A route with no price reads `price unknown`: `RouteAlternative.est_usd` and `PaidChoice.est_usd` are `number | null`.
- `approveRefused(refusal, request)` runs a refused request after the user agreed; `submitGeneration` and `submitCloud` take the refusal as a last argument.

## 0.2.1

- Fix: the models panel no longer offers Rollback. The model store keeps one revision per model since `rightkit-models` 0.7, so the action could only fail with `no_rollback`. `installActions` never returns `'rollback'`; the value stays in its type and the panel still handles it, for hosts that name it.

## 0.2.0

- Changed (breaking): the package is the media-generation panels, not the GenRight app. Removed and left to the app: the app shell (`App`, `main`, `DesktopWorkspace`, `Settings`, `ComingSoon`, window controls, theme wiring, `brand.css`, `shell.css`), onboarding (`Onboarding`, `lib/onboarding`, `lib/setup-steps`, `lib/doctor`, `lib/platform`), legal documents (`legal/documents`, `LegalDocument`), licence (`lib/license`, `LicensePlan`), app updates (`lib/app-update*`) and the KDP workflow (`Kdp`, `kdp-*`). A host builds those from `@rightkit/react-shell`, `@rightkit/onboarding`, `@rightkit/settings-ui`, `@rightkit/legal-ui`, `@rightkit/license` and `@rightkit/app-update`; the dependencies on `@rightkit/app-update`, `legal`, `legal-ui`, `license`, `theme` and the Tauri process and updater plugins are gone.
- Changed (breaking): every panel reaches the engine through the host's client: `setMediaGenClient(client)` (`request`, `approveDraft`, `assetUrl`, `isDesktop`); the default is `tauriClient`. Removed: the 4,003-line browser mock of the engine (`lib/browser-mock-api`, `loadBrowserMock`) and the panel mocks (`production-mock`, `voices-mock`, `character-mock`, `image-quality-mock`, `video-quality-mock`); a browser preview passes its own client.
- Removed (breaking): `studio-data/` (the owner's brand list and copies of `rightkit-prompt-recipes` data). Brands are the host's: `setHostBrands(brands)`; the recipe catalogue reads node edges from the engine (`depends_on`, rightkit-prompt-recipes 0.2.0). `Brand` and the video `Venture` are strings.
- Removed (breaking): `components/MaskBrush` and the painting half of `lib/mask-export`, a copy of `@rightkit/media-ui` `MaskPainter`. `components/MaskEditor` is the mask step over `MaskPainter` (invert through `exportPng({ invert })`, media-ui 0.3.5); the param helpers are `lib/mask-params`.
- UI storage keys are `media-gen.*` (were `genright.*`); Production's fallback navigation event is `media-gen:navigate`.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation (docs/audits/2026-11-11-shape-matrix/reports/genright-redraw.md).

## 0.1.0

- First release. Generative media studio UI: generate, jobs, gallery, recipes, voices and production panels.

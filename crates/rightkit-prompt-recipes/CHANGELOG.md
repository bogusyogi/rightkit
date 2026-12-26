# Changelog

## 0.3.0

- Fixed: approving a recipe draft writes the draft before the single-use approval is spent, so a failed write no longer uses the approval up. Not compiled.
- **Fixed:** `studio.contracts.validate` and `studio.contracts.render` ignore underscore-prefixed `ctx` keys, so a caller cannot switch off the unknown-field or post-render checks. Not compiled.
- Fixed: character training records are written before the submit, a finished LoRA is kept until it can be installed, unreadable `metadata.json` is left alone and needs consent, duplicate and spend-cap refusals no longer spend the approval, and character brands are the host's. A submit fal accepted is committed in the ledger at once and can only be abandoned; a run that stopped before the submit is released; photos are uploaded only if they match the approved hash; a training whose status fal refuses for good, or whose result it does not serve, can be abandoned; an unreadable training record stops new runs; a slow status poll no longer overwrites a closed record; a failed ledger commit is reported. Written, not compiled.
- Fixed: a video negative whose third byte falls inside a multi-byte character panicked (`n[..3]`); the check now uses `str::get`. Written, not compiled.
- Fixed: the video constraint list recognised only an upper-case `NO ` prefix, so "no tattoos" became "NO no tattoos"; the check is now case-insensitive, as the no-X renderer is. Written, not compiled.
- Fixed: Seedance timestamps past 59 s read "00:75"; they now read minutes and seconds ("01:15"), and a negative time reads 00:00. Written, not compiled.
- Fixed, security: `content_root` taken from the host's environment variable refuses a network or device path, as the input `content_root` does. Written, not compiled.
- Changed: references over the model's limit are still cut, but the composed `meta.reference_warning` says how many were not sent, the draft's `warnings` carries it, and `meta.references.types` lists only the references sent. A model with a limit of 0 sends none instead of panicking. Written, not compiled.
- Changed: when a later batch decision is refused, `batch_review`'s error `details` name `applied_draft_ids` (decisions already written and kept) and the failed draft and decision. Written, not compiled.
- Fixed: a refused `templates.save` (wrong `kind`, `slots` or `default_model`) had already replaced the base file of the stored template. The file is now copied last. Not compiled.
- **Breaking**: requires `rightkit-media-gen` 0.3.0, whose types are in this crate's API.
- **Breaking**, security: locking a character with `upload: true` needs the user's one-time approval of its images (`character_upload`; `register_approval_kinds` registers the kind). `confirm_fal_upload` grants nothing.
- Fixed: `character_batch` with `upload: true` was always refused. It now hands `approval_token` and `approval_nonce` to its lock; an upload that needs approval fails the whole call with the lock input as `details.request`, and so does an approved run whose lock fails. Not compiled.
- The swap preflight names the approval kind (`approval_kind`) in place of `confirm_field`.
- Security: character images, image references, template base files, swap slots and `content_root` refuse a network or device path from its text, before the disk is asked (`rightkit_media_gen::caller_path`, 0.2.5). On Windows, looking at such a path contacts that server.
- Added `register_approval_kinds()` (feature `commands`): registers the `recipes`, `recipe_templates` and `video_templates` approval kinds, so `studio.approvals.challenge` resolves a stored draft's inputs (#1516).
- Fixed: a `consent.json` that does not say `consented: true` no longer passes the identifiable-character training gate. Not compiled.
- Fixed: a fal training record or reply naming an address that is not fal's is refused before the API key is sent. Not compiled.
- Fixed: a failed spend-ledger commit after fal charged is said in the training record's note, not dropped. Not compiled.
- Fixed: a regex contract rule whose pattern does not compile is a contract error, not a pass; a Midjourney `sw` that is not a number 0..1000 is refused. Not compiled.
- Fixed: a rewrite-table value with a `$` is written literally; an edit prompt is validated against the model contract as a generated one is. Not compiled.
- Fixed: a host overlay set while a library loads is refused or applied, never silently ignored. Not compiled.
- Fixed: swap templates accept the same media types as recipes (for example `.heic`); a template's stored source URL drops its query and fragment. Not compiled.
- Fixed: a video library's keys keep their authored order when a value names a key earlier. Not compiled.

## 0.2.1 (2026-11-16)

- Added `host`: `host::set_options(HostOptions)` installs once per process (first call wins; a refused call installs nothing) the places where a media host's shipped behaviour differs from the defaults. Every field defaults to today's behaviour, so a host that never calls it is unchanged: `app_name` (default none: the character messages say "This app" / "the app"; a host passes its own name and they read "<name> does not upload LoRA weights" and "Only the <name> app can approve it"), `training_approval_prefix` (default `rightkit-train-v1`: the first segment of the text hashed into a character-training plan id, so the approval basis and every token minted over it is the host's), `content_root_env` (default `RIGHTKIT_CONTENT_ROOT`: the variable the video templates read their content root from), `preflight_source` (default `video_preflight`: the preflight meta `source`, stored in the draft's `composed_meta` and `request.composer_meta` and therefore bound by the draft's approval), `video_brand_order` (default the order given to `brands::set_brands`: the order the video brand error lists the codes in), `omit_node_depends_on` (default `false`: leave `depends_on` out of each node status of `studio.recipes.catalogue`) and `overlay`.
- Added the data overlay (`HostOptions::overlay`): JSON keyed `recipes/<library>` or `video/<library>` merged over the embedded library by key before first use. Objects merge by key (recursively; keys the patch does not name stay, in place), arrays and scalars replace whole, `null` deletes the key, a patch for an unknown library is refused. The merged library is validated before anything is installed (it stays an object, `items` stay objects of objects, the built-in shot contract templates still pass `video_templates::validate_shot_contract`); `HostOptionsError::{AlreadySet, LibrariesInUse, InvalidOverlay}` says why a call was refused. `_brand_defaults` stays the business of `brands::set_brands`, which wins over a `_brand_defaults` key an overlay carries.
- Added `swap_templates::set_downloader(Box<dyn Fn(&str) -> Result<PathBuf, RecipeError> + Send + Sync>)` (feature `commands`): the host's URL downloader for `templates.import`. The error's `code`, `message` and `details` reach the caller unchanged. Without one, a URL import is `downloader_contract_unavailable` as before.
- `recipes::approval_inputs`, `recipes::tpl_approval_inputs` and `video_templates::approval_inputs` (feature `commands`) are public: the approval inputs and displayed hash of a stored draft, for a host's approval registration (`training_approval_inputs` already was).

## 0.2.0

- Changed (breaking): the default build is the pure library over the embedded data: contracts and validator, the recipe composer (`recipes::compose`, `compose_edit`, `libraries`), the image workflow catalogue, the character and LoRA lock data and the video shot-contract templates. It no longer depends on `rightkit-media-gen` or `rightkit-media-gen-approvals`. The `studio.<area>.*` command handlers (`commands`, `dispatch`, each module's `handle`) and the two modules that join the engine's registry (`recipe_catalogue`, `swap_templates`) are behind feature `commands`, a thin adapter over a `rightkit_media_gen::Context`.
- Changed (breaking): fallible calls return `RecipeError` / `RecipeResult` (same `{code, message, details?}` shape); with `commands` it converts to and from `rightkit_media_gen::GenError`, and `dispatch` still returns the engine's result type.
- Removed (breaking): `kdp` and `data/kdp` (one product's Kindle colouring-page workflow; it stays in the GenRight app) and `brands` with `data/brands/brands.json` (the owner's brand list and the `studio.brands.*` commands; the gallery's brand catalogue in `rightkit-media-gen` is the host-registered one).
- Added `brands` (new content): the host's brands. `brands::set_brands(Brands { codes, defaults })` installs the brand codes a request may carry and their per-library defaults (`recipes/<library>` and `video/<library>` keys); `NA` (no brand) is always accepted. The shipped data no longer carries the owner's `_brand_defaults`, brand list or venture list; `catalog::brands()`, the video venture check and the video brand check read the host's set.
- Removed owner brand names from the video template data (ad patterns, aesthetics, text overlays). The video preflight meta `source` is `video_preflight`.
- `studio.recipes.catalogue` reports each node's `depends_on`, so a UI reads the graph edges from the engine instead of embedding the seeded files.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation (docs/audits/2026-11-11-shape-matrix/reports/genright-redraw.md).

## Unreleased

- Added `brand_commands` (feature `commands`): `studio.brands.list`, `studio.brands.get` and `studio.brands.infer` over the catalogue the host registers with `rightkit_media_gen::gallery::set_brand_catalog`; the host's own brand data and startup call stay in the app. Written, not compiled.
- Fixed: a swap candidate whose dry run gave no `est_usd` was priced at the largest number and offered as usable; it is now `usable: false` with reason "the dry run gave no price". Written, not compiled.
- Fixed: `templates.list` dropped a template whose `template.json` could not be read, with no word; it now lists such folders under `unreadable` (`code`, `message`) and still lists the rest. Written, not compiled.
- Draft approvals (`issue`, `gate`, `consume`, `approval_fields`) come from `rightkit-media-gen-approvals` 0.1.0, where the GenRight approvals moved when `rightkit-approvals` 0.2.0 became the one approvals core (decision 3 of the 2026-11-11 shape review, taken on the recommended option, pending the owner's confirmation). Same calls, same records; a challenge issued before the move is not read (the app asks for a new one).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from GenRight (genright-studio recipes, contracts, catalog, characters, brands, kdp, video and swap templates).

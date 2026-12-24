# rightkit-video-gen

Generated media in a video project, for a host engine: `generate` with placement, `assemble` over a
shot list with resume and render, `recover` after a restart, one-shot `regenerate` of a generated
source, the imported asset library and B-roll over silent stretches.

The host supplies a `Host`: where the engine and the editing tools are, the engine's app id and
product name, the consumer name, track ids, defaults, the cancel registry and the event sink. Its
wording and rendering stay in the host.

`handle_method` routes the wire methods (`<engine id>.status`, `assets.place`, `generate`,
`assemble` and the rest), reads their params, answers dry runs and registers the job a running
command can be cancelled by. The host adds `Hooks`: its renderer and its silence finder.

Every command that submits a generation is one the host calls on a person's request. Recovery submits
only what was journaled and never answered, and asks again for a refused request only when told to.

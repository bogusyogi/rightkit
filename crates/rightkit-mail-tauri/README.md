# rightkit-mail-tauri

The Tauri side of a desktop mail app built on `rightkit-mail-engine`. The app keeps its theme,
wording, page layout, tray, menu and shell plugin options.

`shell::run(&CONFIG, &shell::startup::NoExtension)` is the whole desktop start. The one
`shell::ShellConfig` holds names, copy, the data-move page, window labels, update hosts, the legal
manifest, the preference keys and callbacks (mail host, Tauri context, shell plugin). The crate owns
the start-up order and refusals, the data-move window, data roots and instance holds, mailto and
second launch, the updater, renderer log, legal receipt and preference services, the window icon and
the WebView2 profile. In its shell plugin the app applies `shell::hold_external_links` and, on
macOS, `shell::reveal_on_menu`. A second entry point implements `shell::startup::StartupExtension`.

An app that builds its own shell keeps this order: `rightkit_mail_engine::host::install`,
`verify_at_startup()`, `ipc::start`, then a builder that registers `image_protocol` under the host's
image scheme, calls `setup` inside its setup closure and passes `invoke_handler()`.

The handler includes the shell's commands and refuses outside changes while
`rightkit_mail_engine::outside` holds them. `command_names()` lists the mail commands.

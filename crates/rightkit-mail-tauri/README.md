# rightkit-mail-tauri

The Tauri side of a desktop mail app built on `rightkit-mail-engine`. The app keeps its own
builder, shell plugin, host services, tray, menu and wording.

Order in the app: `rightkit_mail_engine::host::install`, `verify_at_startup()`, `ipc::start`, then
a builder that registers `image_protocol` under the host's image scheme, calls `setup` inside its
setup closure and passes `invoke_handler()`.

The handler includes the shell's commands and refuses outside changes while
`rightkit_mail_engine::outside` holds them. `command_names()` lists the mail commands.

# rightkit-agent-server-tui

Terminal UI host of `rightkit-agent-server`: the event loop over `rightkit-terminal-ui`, panes,
pickers, project screens and image input. The server passes what the screen needs of it in a
`ServerHost` when it calls `tui_host::drive`. Apps depend on `rightkit-agent-server`.

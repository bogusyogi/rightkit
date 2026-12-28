# rightkit-remote-desktop-service

Remote desktop inside an app engine. The engine keeps the session, the screen process (which holds the OS
capture and input permissions) connects over a local socket, and the app carries the sealed signals.

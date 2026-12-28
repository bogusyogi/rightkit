# rightkit-remote-desktop-session

Both ends of a remote desktop session. The app supplies `ScreenHost` (capture, encoder, input
injection) and `SignalRoute` (carries sealed bytes), then calls `step` in a loop.

- `HostSession::new` needs the owner's `Grant`. The viewer starts view-only; `grant_control` gives
  the control lease and only works when the grant's scope is `Control`.
- Frames go through the `FrameSink` passed to `ScreenHost::start`. Capture runs only while there is
  a selected path and the session allows frames.
- `stop` and `revoke` end capture, release held input and close the peer before returning.
- `ViewerSession` yields frames, geometry and path, and sends numbered, stamped input.

Media is direct unless the grant's `RelayPolicy` allows the owner's TURN. Then, after a few
seconds with no direct path, `step` reports `CredentialsNeeded`: persist the ledger, ask the
owner's signaling Worker and call `issued`. The same peer restarts ICE, so the certificate bound
by the sealed envelope does not change. `RevokeRelay` asks for the credentials to be revoked.
No other relay is ever used.

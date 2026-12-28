# rightkit-remote-desktop-win

The Windows host side of an interactive remote desktop. The app picks a monitor from `monitors()`, starts a `Session`
with a sink, and gets H.264 access units (Annex B, parameter sets on every keyframe) plus notices. The transport,
authorization and the visible host indicator belong to the app.

- View only until `Session::set_control(true)`.
- Input carries the geometry generation of the frame it was aimed at; after a display change old input is refused.
- On the lock screen or secure desktop no frames are sent and input is refused.
- Held keys and buttons are released when control is turned off, the display changes and the session stops.
- Elevated windows ignore injected input from a non-elevated process.
- Needs a hardware H.264 encoder; there is no software fallback.

No audio, clipboard or recording. On other systems every call returns `Error::Unsupported`.

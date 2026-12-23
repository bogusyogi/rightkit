# rightkit-a11y-win

UI Automation provider for self-painted Win32 windows. The app supplies a `Host` (class name, framework id, a builder for the
window's own element tree, an offscreen test), publishes further areas with `publish`, and answers `WM_GETOBJECT` with
`get_object`. One host per process.

//go:build !windows && !darwin

package owner

// frontmostApp is focus_watch::frontmost off Windows and macOS: none.
func frontmostApp() *string { return nil }

// startMonitor: there is no foreground monitor off Windows and macOS (Linux hidden launches run
// no focus watch). It reports failure so a watch started here fails its proof closed.
func startMonitor(w *foregroundWatch) (func(), bool) { return nil, false }

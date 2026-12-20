//go:build unix && !darwin

package owner

import "time"

// spawnBundle: the `open` launch of an app bundle exists on macOS only.
func spawnBundle(spec OwnerLaunch, tokenFile, logPath string, deadline time.Time, focus FocusWatch) (*child, error) {
	return nil, errf("the launch of an app bundle through `open` exists on macOS only")
}

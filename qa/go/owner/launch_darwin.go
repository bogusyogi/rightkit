//go:build darwin

package owner

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"
)

func runBounded(timeout time.Duration, name string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	out, err := exec.CommandContext(ctx, name, args...).Output()
	if ctx.Err() != nil {
		return "", errf("%s did not finish within %s", name, timeout)
	}
	return string(out), err
}

// resolveBundleExecutable is control::resolve_bundle_executable: the CFBundleExecutable of the
// bundle, as the path of an existing file under Contents/MacOS, or "".
func resolveBundleExecutable(bundle string) string {
	out, err := runBounded(30*time.Second, "plutil", "-extract", "CFBundleExecutable", "raw", "-o", "-",
		filepath.Join(bundle, "Contents", "Info.plist"))
	if err != nil {
		return ""
	}
	name := strings.TrimSpace(out)
	if !executableNameOK(name) {
		return ""
	}
	exe := filepath.Join(bundle, "Contents", "MacOS", name)
	if fi, err := os.Stat(exe); err != nil || !fi.Mode().IsRegular() {
		return ""
	}
	return exe
}

// readBundleID is desktop_mac::read_bundle_id: the CFBundleIdentifier from Spotlight, else from
// the Info.plist; "" when neither answers.
func readBundleID(bundle string) string {
	if v, err := runBounded(30*time.Second, "mdls", "-raw", "-name", "kMDItemCFBundleIdentifier", bundle); err == nil {
		if v = strings.TrimSpace(v); v != "" && v != "(null)" {
			return v
		}
	}
	v, err := runBounded(30*time.Second, "defaults", "read", filepath.Join(bundle, "Contents", "Info.plist"), "CFBundleIdentifier")
	if err != nil {
		return ""
	}
	return strings.TrimSpace(v)
}

// armedWebviewIdentifier is snapshot::armed_webview_identifier: the app identifier whose WebKit
// data the armed snapshot holds, "" if none.
func armedWebviewIdentifier() string {
	path := ArmedMarkerPath()
	if path == "" {
		path, _ = os.LookupEnv(MarkerEnv)
	}
	if path == "" {
		return ""
	}
	m, err := readMarker(path)
	if err != nil {
		return ""
	}
	b, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	var extra struct {
		WebviewIdentifier *string `json:"webviewIdentifier"`
	}
	if json.Unmarshal(b, &extra) != nil || extra.WebviewIdentifier == nil {
		return ""
	}
	_ = m
	return *extra.WebviewIdentifier
}

// spawnBundle is the macOS spawn of owner_launch.rs: `open` starts the app bundle (hidden: `-g -j
// -n`, never frontmost) with the token-file variable, then the app's pid is found by its
// executable path. The app is not our child, so the returned child has no process handle.
func spawnBundle(spec OwnerLaunch, tokenFile, logPath string, deadline time.Time, focus FocusWatch) (*child, error) {
	resolvedBinary, err := filepath.EvalSymlinks(spec.Binary)
	if err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	b, err := bundleOf(resolvedBinary)
	if err != nil {
		return nil, err
	}
	bundle, err := filepath.EvalSymlinks(b)
	if err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	if configured := armedWebviewIdentifier(); configured != "" {
		if launched := readBundleID(bundle); configured != launched {
			return nil, errf("[snapshot] app_identifier %q is not the CFBundleIdentifier %q of %s; the webview snapshot would hold another app's data", configured, launched, bundle)
		}
	}
	needle := bundle + "/Contents/MacOS/"
	if t, ok := focus.(interface{ trackPrefix(string) }); ok {
		if exe := resolveBundleExecutable(bundle); exe != "" {
			t.trackPrefix(exe)
		}
	}
	args, err := openArgs(spec, tokenFile, logPath, bundle)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "open", args...)
	cmd.Dir = spec.RunDir
	if out, err := cmd.CombinedOutput(); err != nil {
		if ctx.Err() != nil {
			return nil, errf("`open` did not return within 60s")
		}
		return nil, errf("open exited %v: %s", err, strings.TrimSpace(string(out)))
	}
	for {
		if out, err := runBounded(30*time.Second, "ps", "-ax", "-o", "pid=,command="); err == nil {
			if pids, perr := parsePsPids(out, needle); perr == nil && len(pids) > 0 {
				done := make(chan struct{})
				close(done)
				return &child{pid: pids[0], done: done}, nil
			}
		}
		if !time.Now().Before(deadline) {
			return nil, errf("launched app pid not found")
		}
		time.Sleep(100 * time.Millisecond)
	}
}

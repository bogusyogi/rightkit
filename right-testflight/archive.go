package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

// Settings is an app's right-testflight.json. Its paths start from the folder it is in.
type Settings struct {
	Project      string            `json:"project"`
	ProjectSpec  string            `json:"projectSpec"` // for xcodegen; empty when the project is committed
	Scheme       string            `json:"scheme"`
	Team         string            `json:"team"`
	BundleID     string            `json:"bundleId"`
	FromEnv      []string          `json:"fromEnv"`      // build settings taken from the environment variable of the same name
	Info         map[string]any    `json:"info"`         // values the finished app's Info.plist must have
	SwiftPackage string            `json:"swiftPackage"` // the committed Package.resolved
	SwiftMacros  map[string]string `json:"swiftMacros"`  // packages whose macros may run, and the commit each must be at
	Groups       []string          `json:"groups"`       // "*" means every group
	BetaReview   bool              `json:"betaReview"`   // ask Apple for the review that outside testers need
}

// Build is testflight.json in the finished folder: everything the upload needs.
type Build struct {
	Commit     string   `json:"commit"`
	BundleID   string   `json:"bundleId"`
	Version    string   `json:"version"`
	Number     string   `json:"build"`
	File       string   `json:"file"`
	Size       int64    `json:"size"`
	SHA256     string   `json:"sha256"`
	Groups     []string `json:"groups"`
	BetaReview bool     `json:"betaReview"`
}

const buildFile = "testflight.json"

var (
	plainName = regexp.MustCompile(`^[A-Za-z_][A-Za-z0-9_]*$`)
	commitID  = regexp.MustCompile(`^[0-9a-f]{40}$`)
)

func ReadSettings(path string) (*Settings, error) {
	content, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	s := &Settings{}
	decoder := json.NewDecoder(bytes.NewReader(content))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(s); err != nil {
		return nil, fmt.Errorf("%s: %w", filepath.Base(path), err)
	}
	for name, value := range map[string]string{"project": s.Project, "scheme": s.Scheme, "team": s.Team, "bundleId": s.BundleID} {
		if value == "" || strings.HasPrefix(value, "-") {
			return nil, fmt.Errorf("%s: %s is missing or starts with a dash", filepath.Base(path), name)
		}
	}
	if len(s.Groups) == 0 {
		return nil, fmt.Errorf("%s: groups is empty; name the TestFlight groups, or \"*\" for all", filepath.Base(path))
	}
	if len(s.SwiftMacros) > 0 && s.SwiftPackage == "" {
		return nil, fmt.Errorf("%s: swiftMacros needs swiftPackage, the committed Package.resolved", filepath.Base(path))
	}
	for _, name := range s.FromEnv {
		if !plainName.MatchString(name) {
			return nil, fmt.Errorf("%s: %q is not a build setting name", filepath.Base(path), name)
		}
	}
	return s, nil
}

// Archive builds the app in the settings' folder and leaves the signed .ipa and testflight.json in out, which must not exist.
func Archive(settingsPath, commit, out string, now time.Time) (*Build, error) {
	s, err := ReadSettings(settingsPath)
	if err != nil {
		return nil, err
	}
	root, err := filepath.Abs(filepath.Dir(settingsPath))
	if err != nil {
		return nil, err
	}
	if out, err = filepath.Abs(out); err != nil {
		return nil, err
	}
	if _, err := os.Stat(out); !errors.Is(err, os.ErrNotExist) {
		return nil, fmt.Errorf("%s exists already", out)
	}
	if err := atCommit(root, commit); err != nil {
		return nil, err
	}
	var values []string
	for _, name := range s.FromEnv {
		value := os.Getenv(name)
		if value == "" {
			return nil, fmt.Errorf("the environment variable %s is not set", name)
		}
		values = append(values, name+"="+value)
	}
	scratch, err := os.MkdirTemp(filepath.Dir(out), ".right-testflight-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(scratch)

	if s.ProjectSpec != "" {
		if err := run(root, "xcodegen", "generate", "--spec", s.ProjectSpec); err != nil {
			return nil, err
		}
	}
	trust, err := s.trustSwift(root)
	if err != nil {
		return nil, err
	}
	// The minute in UTC: it always grows, and no counter has to be kept.
	number := now.UTC().Format("200601021504")
	archive := filepath.Join(scratch, "App.xcarchive")
	args := []string{"-project", s.Project, "-scheme", s.Scheme, "-configuration", "Release", "-destination", "generic/platform=iOS",
		"-archivePath", archive, "-derivedDataPath", filepath.Join(scratch, "derived"),
		"DEVELOPMENT_TEAM=" + s.Team, "CURRENT_PROJECT_VERSION=" + number}
	args = append(append(args, values...), "-allowProvisioningUpdates")
	if err := run(root, "xcodebuild", append(append(args, trust...), "archive")...); err != nil {
		return nil, err
	}
	options := filepath.Join(scratch, "export.plist")
	content, err := json.Marshal(map[string]any{"destination": "export", "manageAppVersionAndBuildNumber": false, "method": "app-store-connect",
		"signingStyle": "automatic", "stripSwiftSymbols": true, "teamID": s.Team, "uploadSymbols": true})
	if err != nil {
		return nil, err
	}
	if err := os.WriteFile(options, content, 0o600); err != nil {
		return nil, err
	}
	if err := run(root, "plutil", "-convert", "xml1", options); err != nil {
		return nil, err
	}
	exported := filepath.Join(scratch, "export")
	if err := run(root, "xcodebuild", "-exportArchive", "-archivePath", archive, "-exportPath", exported, "-exportOptionsPlist", options,
		"-allowProvisioningUpdates"); err != nil {
		return nil, err
	}
	found, err := filepath.Glob(filepath.Join(exported, "*.ipa"))
	if err != nil || len(found) != 1 {
		return nil, fmt.Errorf("Xcode left %d .ipa files, not one", len(found))
	}
	version, err := s.checkIPA(found[0], filepath.Join(scratch, "opened"), number)
	if err != nil {
		return nil, err
	}
	if err := atCommit(root, commit); err != nil {
		return nil, fmt.Errorf("while it was building: %w", err)
	}
	sealed := filepath.Join(scratch, "sealed")
	if err := os.Mkdir(sealed, 0o755); err != nil {
		return nil, err
	}
	b := &Build{Commit: commit, BundleID: s.BundleID, Version: version, Number: number, File: filepath.Base(found[0]), Groups: s.Groups, BetaReview: s.BetaReview}
	if err := os.Rename(found[0], filepath.Join(sealed, b.File)); err != nil {
		return nil, err
	}
	if b.Size, b.SHA256, _, err = hashes(filepath.Join(sealed, b.File)); err != nil {
		return nil, err
	}
	if content, err = json.MarshalIndent(b, "", "  "); err != nil {
		return nil, err
	}
	if err := os.WriteFile(filepath.Join(sealed, buildFile), append(content, '\n'), 0o644); err != nil {
		return nil, err
	}
	return b, os.Rename(sealed, out)
}

func atCommit(root, commit string) error {
	if !commitID.MatchString(commit) {
		return errors.New("--commit needs the full commit")
	}
	head, err := output(root, "git", "rev-parse", "HEAD")
	if err != nil {
		return err
	}
	if strings.TrimSpace(string(head)) != commit {
		return fmt.Errorf("the project is at %s, not at %s", strings.TrimSpace(string(head)), commit)
	}
	changed, err := output(root, "git", "status", "--porcelain")
	if err == nil && len(changed) > 0 {
		err = fmt.Errorf("the project has changes that are not in the commit:\n%s", changed)
	}
	return err
}

// trustSwift lets the named packages' macros run without Xcode's question, once each is at the commit the settings name.
func (s *Settings) trustSwift(root string) ([]string, error) {
	if s.SwiftPackage == "" {
		return nil, nil
	}
	content, err := os.ReadFile(filepath.Join(root, s.SwiftPackage))
	if err != nil {
		return nil, err
	}
	if err := checkPins(content, s.SwiftMacros); err != nil {
		return nil, fmt.Errorf("%s: %w", s.SwiftPackage, err)
	}
	used := filepath.Join(root, s.Project, "project.xcworkspace", "xcshareddata", "swiftpm", "Package.resolved")
	if err := os.MkdirAll(filepath.Dir(used), 0o755); err != nil {
		return nil, err
	}
	if err := os.WriteFile(used, content, 0o644); err != nil {
		return nil, err
	}
	flags := []string{"-disableAutomaticPackageResolution", "-onlyUsePackageVersionsFromResolvedFile"}
	if len(s.SwiftMacros) > 0 {
		flags = append(flags, "-skipMacroValidation")
	}
	return flags, nil
}

func checkPins(resolved []byte, want map[string]string) error {
	var file struct {
		Pins []struct {
			Identity string `json:"identity"`
			State    struct {
				Revision string `json:"revision"`
			} `json:"state"`
		} `json:"pins"`
	}
	if err := json.Unmarshal(resolved, &file); err != nil {
		return err
	}
	at := map[string]string{}
	for _, pin := range file.Pins {
		at[pin.Identity] = pin.State.Revision
	}
	for name, revision := range want {
		if at[name] != revision || revision == "" {
			return fmt.Errorf("%s is at %q, but its macros are trusted only at %q", name, at[name], revision)
		}
	}
	return nil
}

// checkIPA opens the finished file and checks what Apple would refuse, or worse, accept. It returns the app's version.
func (s *Settings) checkIPA(ipa, dir, number string) (string, error) {
	if err := run("", "ditto", "-x", "-k", ipa, dir); err != nil {
		return "", err
	}
	apps, err := filepath.Glob(filepath.Join(dir, "Payload", "*.app"))
	if err != nil || len(apps) != 1 {
		return "", fmt.Errorf("%s holds %d apps, not one", filepath.Base(ipa), len(apps))
	}
	app := apps[0]
	if err := r2upload.CheckFolderHasNoQACode(app); err != nil {
		return "", err
	}
	if err := run("", "codesign", "--verify", "--deep", "--strict", app); err != nil {
		return "", err
	}
	info, err := plist(filepath.Join(app, "Info.plist"))
	if err != nil {
		return "", err
	}
	version, _ := info["CFBundleShortVersionString"].(string)
	if err := s.checkInfo(info, version, number); err != nil {
		return "", err
	}
	programs := []string{app}
	for _, pattern := range []string{"PlugIns/*.appex", "Extensions/*.appex", "Watch/*.app", "Watch/*.app/PlugIns/*.appex", "AppClips/*.app"} {
		inside, err := filepath.Glob(filepath.Join(app, pattern))
		if err != nil {
			return "", err
		}
		programs = append(programs, inside...)
	}
	for _, program := range programs {
		name := filepath.Base(program)
		about, err := plist(filepath.Join(program, "Info.plist"))
		if err != nil {
			return "", err
		}
		if about["CFBundleVersion"] != number || about["CFBundleShortVersionString"] != version {
			return "", fmt.Errorf("%s is %v (%v), but the app is %s (%s)", name, about["CFBundleShortVersionString"], about["CFBundleVersion"], version, number)
		}
		rights, err := entitlements(program)
		if err != nil {
			return "", err
		}
		if err := checkRights(rights); err != nil {
			return "", fmt.Errorf("%s: %w", name, err)
		}
	}
	return version, s.checkProfile(filepath.Join(app, "embedded.mobileprovision"), dir)
}

func (s *Settings) checkInfo(info map[string]any, version, number string) error {
	if version == "" || info["CFBundleVersion"] != number || info["CFBundleIdentifier"] != s.BundleID {
		return fmt.Errorf("the app is %v %q (%v), not %s (%s)", info["CFBundleIdentifier"], version, info["CFBundleVersion"], s.BundleID, number)
	}
	for key, want := range s.Info {
		if info[key] != want {
			return fmt.Errorf("Info.plist has %s %v, not %v", key, info[key], want)
		}
	}
	return nil
}

func checkRights(rights map[string]any) error {
	if rights["get-task-allow"] == true {
		return errors.New("a debugger may attach to it (get-task-allow), so it is not a release")
	}
	if push, set := rights["aps-environment"]; set && push != "production" {
		return fmt.Errorf("its push notifications are set to %v, not production", push)
	}
	return nil
}

// checkProfile refuses a profile for development, named devices or a company's own phones. The parts are read one by one, because a
// profile also holds dates, which plutil cannot turn into JSON.
func (s *Settings) checkProfile(profile, dir string) error {
	content, err := output("", "security", "cms", "-D", "-i", profile)
	if err != nil {
		return err
	}
	path := filepath.Join(dir, "profile.plist")
	if err := os.WriteFile(path, content, 0o600); err != nil {
		return err
	}
	content, err = output("", "plutil", "-extract", "Entitlements", "json", "-o", "-", path)
	if err != nil {
		return err
	}
	var rights map[string]any
	if err := json.Unmarshal(content, &rights); err != nil {
		return err
	}
	if want := s.Team + "." + s.BundleID; rights["application-identifier"] != want {
		return fmt.Errorf("the profile is for %v, not %s", rights["application-identifier"], want)
	}
	for _, key := range []string{"ProvisionedDevices", "ProvisionsAllDevices"} {
		if exec.Command("plutil", "-extract", key, "xml1", "-o", "-", path).Run() == nil {
			return fmt.Errorf("the profile has %s, so it is not one for the App Store", key)
		}
	}
	return checkRights(rights)
}

func plist(path string) (map[string]any, error) {
	content, err := output("", "plutil", "-convert", "json", "-o", "-", path)
	if err != nil {
		return nil, err
	}
	var values map[string]any
	err = json.Unmarshal(content, &values)
	return values, err
}

func entitlements(program string) (map[string]any, error) {
	content, err := output("", "codesign", "-d", "--entitlements", "-", "--xml", program)
	if err != nil {
		return nil, err
	}
	command := exec.Command("plutil", "-convert", "json", "-o", "-", "-")
	command.Stdin = bytes.NewReader(content)
	if content, err = command.Output(); err != nil {
		return nil, fmt.Errorf("%s: its entitlements cannot be read: %w", filepath.Base(program), err)
	}
	var values map[string]any
	err = json.Unmarshal(content, &values)
	return values, err
}

func output(dir, name string, args ...string) ([]byte, error) {
	command := exec.Command(name, args...)
	command.Dir = dir
	var problems bytes.Buffer
	command.Stderr = &problems
	content, err := command.Output()
	if err != nil {
		return nil, fmt.Errorf("%s %s: %w: %s", name, args[0], err, lastLines(problems.Bytes()))
	}
	return content, nil
}

// run keeps the output for the error: xcodebuild prints thousands of lines, and the build settings in its first ones.
func run(dir, name string, args ...string) error {
	command := exec.Command(name, args...)
	command.Dir = dir
	said, err := command.CombinedOutput()
	if err != nil {
		return fmt.Errorf("%s: %w:\n%s", name, err, lastLines(said))
	}
	return nil
}

func lastLines(said []byte) string {
	lines := strings.Split(strings.TrimSpace(string(said)), "\n")
	problems := slices.DeleteFunc(slices.Clone(lines), func(line string) bool { return !strings.Contains(line, "error:") })
	return strings.Join(append(problems, lines[max(0, len(lines)-15):]...), "\n")
}

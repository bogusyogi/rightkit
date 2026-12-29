package main

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

// Identity is a Windows package with no program in it. It gives an installed app a name of its own in Windows Settings, such as a
// microphone switch. right-package's `sign` command signs it from the app's installer hook.
type Identity struct {
	To       string            `json:"to"`       // the .msix to make
	Manifest string            `json:"manifest"` // the AppxManifest.xml; its version is replaced by the app's
	Version  string            `json:"version"`  // the JSON file whose "version" is the app's
	Assets   map[string]string `json:"assets"`   // a name in the package's Assets folder, and the PNG it is
	Copies   string            `json:"copies"`   // the folder that gets the same PNGs for the installer: Windows reads them beside the app
}

var (
	pngName     = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*\.png$`)
	identityTag = regexp.MustCompile(`<Identity\b[^>]*>`)
	itsVersion  = regexp.MustCompile(`\bVersion="[^"]*"`)
)

func (i Identity) problem(inside func(string) bool) string {
	paths := []string{i.To, i.Manifest, i.Version, i.Copies}
	for name, from := range i.Assets {
		if !pngName.MatchString(name) {
			return fmt.Sprintf("has an asset called %q, which is not a plain .png name", name)
		}
		paths = append(paths, from)
	}
	switch {
	case slices.ContainsFunc(paths, func(p string) bool { return !inside(p) }):
		return "needs to, manifest, version, copies and assets below this file"
	case !strings.HasSuffix(i.To, ".msix"):
		return "is not an .msix file"
	case len(i.Assets) == 0:
		return "needs assets"
	}
	return ""
}

// stamp gives the manifest the app's version, in the four parts Windows wants.
func stamp(manifest, version string) (string, error) {
	parts := strings.Split(version, ".")
	if len(parts) != 3 || slices.ContainsFunc(parts, func(p string) bool { _, err := strconv.ParseUint(p, 10, 16); return err != nil }) {
		return "", fmt.Errorf("version %q is not three numbers up to 65535", version)
	}
	tags := identityTag.FindAllString(manifest, -1)
	if len(tags) != 1 || len(itsVersion.FindAllString(tags[0], -1)) != 1 {
		return "", errors.New("the manifest needs one Identity with one Version")
	}
	return strings.Replace(manifest, tags[0], itsVersion.ReplaceAllString(tags[0], `Version="`+version+`.0"`), 1), nil
}

func (i Identity) build(root tree) error {
	version, err := appVersion(root, i.Version)
	if err != nil {
		return err
	}
	manifest, err := root.read(i.Manifest)
	if err != nil {
		return err
	}
	stamped, err := stamp(string(manifest), version)
	if err != nil {
		return err
	}
	makepri, err1 := kitTool("makepri.exe")
	makeappx, err2 := kitTool("makeappx.exe")
	work, err3 := os.MkdirTemp("", "right-stage-")
	if err := errors.Join(err1, err2, err3); err != nil {
		return err
	}
	defer os.RemoveAll(work)
	pack := filepath.Join(work, "package")
	for name, from := range i.Assets {
		picture, err := root.read(from)
		if err != nil {
			return err
		}
		if err := errors.Join(write(filepath.Join(pack, "Assets", name), bytes.NewReader(picture), "", 0o644),
			root.write(path.Join(clean(i.Copies), name), bytes.NewReader(picture), "", 0o644)); err != nil {
			return err
		}
	}
	index, settings, back := filepath.Join(pack, "resources.pri"), filepath.Join(work, "priconfig.xml"), filepath.Join(work, "back")
	to, err := root.path(i.To)
	if err := errors.Join(err, os.WriteFile(filepath.Join(pack, "AppxManifest.xml"), []byte(stamped), 0o644), root.mkdir(path.Dir(clean(i.To)))); err != nil {
		return err
	}
	for _, command := range [][]string{
		{makepri, "createconfig", "/cf", settings, "/dq", "en-US", "/o"},
		{makepri, "new", "/pr", pack, "/cf", settings, "/of", index, "/o"},
		{makeappx, "pack", "/o", "/d", pack, "/nv", "/p", to},
		{makeappx, "unpack", "/p", to, "/d", back, "/o", "/nv"},
		{makepri, "dump", "/if", filepath.Join(back, "resources.pri"), "/of", filepath.Join(work, "dump.xml"), "/o"},
	} {
		if _, err := output(command[0], command[1:]...); err != nil {
			return err
		}
	}
	// A logo the index does not name shows as a blank icon, and nothing else says so.
	dump, err := os.ReadFile(filepath.Join(work, "dump.xml"))
	if err != nil {
		return err
	}
	for name := range i.Assets {
		plain, _, _ := strings.Cut(name, ".targetsize-")
		if !strings.Contains(string(dump), strings.TrimSuffix(plain, ".png")) {
			return fmt.Errorf("the package's index does not name %s", name)
		}
		if _, err := os.Stat(filepath.Join(back, "Assets", name)); err != nil {
			return fmt.Errorf("the package does not hold %s: %w", name, err)
		}
	}
	return nil
}

// kitTool finds a tool of the newest Windows SDK.
func kitTool(name string) (string, error) {
	found, _ := filepath.Glob(filepath.Join(os.Getenv("ProgramFiles(x86)"), "Windows Kits", "10", "bin", "10.*", "x64", name))
	if len(found) == 0 {
		return "", fmt.Errorf("%s is not installed: it comes with the Windows SDK", name)
	}
	version := func(path string) (parts []int) {
		for _, p := range strings.Split(filepath.Base(filepath.Dir(filepath.Dir(path))), ".") {
			n, _ := strconv.Atoi(p)
			parts = append(parts, n)
		}
		return parts
	}
	return slices.MaxFunc(found, func(a, b string) int { return slices.Compare(version(a), version(b)) }), nil
}

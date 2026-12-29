package pack

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

// UnsignedImage makes a folder holding a disk image of an app that nobody signed, to check a build before signing exists.
// The image's name and the manifest both say it is unsigned, and the uploader refuses the folder. It is made only when
// asked for by name: packaging that cannot sign fails, it never falls back to this.
func (j *Job) UnsignedImage() error {
	if runtime.GOOS != "darwin" {
		return errors.New("a disk image is made on a Mac")
	}
	if filepath.Ext(j.App) != ".app" {
		return fmt.Errorf("%s is not a Mac .app", j.App)
	}
	if err := os.MkdirAll(filepath.Dir(j.Out), 0o755); err != nil {
		return err
	}
	return j.with(filepath.Dir(j.Out), func(scratch string) error {
		about, err := readInfo(j.App)
		if err != nil {
			return err
		}
		hosts, err := hostsOf(filepath.Join(j.App, "Contents", "MacOS", about.Program))
		if err != nil {
			return err
		}
		sealed := filepath.Join(scratch, "sealed")
		if err := os.Mkdir(sealed, 0o755); err != nil {
			return err
		}
		arch := "universal"
		if len(hosts) == 1 {
			arch = strings.ReplaceAll(hosts[0], "x86_64", "x64")
		}
		image := sealedFile{Role: "installer", Name: fmt.Sprintf("%s_%s_%s-unsigned.dmg", about.Name, about.Version, arch)}
		j.Log("making " + image.Name)
		if err := makeImage(j.App, filepath.Join(sealed, image.Name), "", scratch); err != nil {
			return err
		}
		if err := image.measure(sealed); err != nil {
			return err
		}
		text, err := json.MarshalIndent(map[string]any{
			"schema": 1, "unsigned": true, "version": about.Version, "commit": j.Commit, "platform": "mac",
			"checkpoints": []string{"unsigned"},
			"sealedAt":    time.Now().UTC().Format(time.RFC3339),
			"files":       []sealedFile{image},
		}, "", "  ")
		if err != nil {
			return err
		}
		if err := os.WriteFile(filepath.Join(sealed, "release-manifest.json"), append(text, '\n'), 0o644); err != nil {
			return err
		}
		return os.Rename(sealed, j.Out)
	})
}

package pack

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

type sealedFile struct {
	Role      string `json:"role"`
	Name      string `json:"name"`
	SHA256    string `json:"sha256"`
	SizeBytes int64  `json:"sizeBytes"`
}

type route struct {
	Role      string `json:"role"`
	Name      string `json:"name"`
	Signature string `json:"signature,omitempty"`
	Key       string `json:"key"`
	Platform  string `json:"platform,omitempty"`
}

// contents is what one packaging made.
type contents struct {
	version, platform string
	files             []sealedFile
	patch, update     []route
}

// seal writes release-manifest.json, then has the uploader read the folder: a package it would refuse is never finished.
func (j *Job) seal(folder string, made *contents) error {
	for i := range made.files {
		if err := made.files[i].measure(folder); err != nil {
			return err
		}
	}
	text, err := json.MarshalIndent(map[string]any{
		"schema": 1, "app": j.Config.App, "version": made.version, "commit": j.Commit, "platform": made.platform,
		"distribution":        j.Config.distribution(),
		"rightReleaseVersion": "right-package-1",
		"checkpoints":         []string{"signed", "sealed"},
		"sealedAt":            time.Now().UTC().Format(time.RFC3339),
		"files":               made.files,
		"routes":              map[r2upload.Tier][]route{r2upload.Patch: made.patch, r2upload.Update: made.update},
	}, "", "  ")
	if err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(folder, "release-manifest.json"), append(text, '\n'), 0o644); err != nil {
		return err
	}
	tiers := []r2upload.Tier{r2upload.Patch, r2upload.Update}
	if j.Config.Repository != "" || len(made.update) == 0 {
		tiers = tiers[:1] // everything on GitHub is public, and an app that does not update itself has only its installer
	}
	for _, tier := range tiers {
		plan, err := r2upload.NewPlan(folder, tier, "", "")
		if err == nil {
			err = r2upload.CheckNoQACode(plan)
		}
		if err != nil {
			return fmt.Errorf("the finished package could not be uploaded as a %s: %w", tier, err)
		}
	}
	return nil
}

func (f *sealedFile) measure(folder string) error {
	file, err := os.Open(filepath.Join(folder, f.Name))
	if err != nil {
		return err
	}
	defer file.Close()
	hash := sha256.New()
	if f.SizeBytes, err = io.Copy(hash, file); err != nil {
		return err
	}
	f.SHA256 = hex.EncodeToString(hash.Sum(nil))
	return nil
}

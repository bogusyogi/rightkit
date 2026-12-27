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

// seal writes release-manifest.json, then has the uploader read the folder: a package it would refuse is never finished.
func (j *Job) seal(folder string, r *ready, image, updater string) error {
	var files []sealedFile
	for _, f := range []sealedFile{{Role: "installer", Name: image}, {Role: "updater", Name: updater}, {Role: "updater-signature", Name: updater + ".sig"}} {
		if err := f.measure(folder); err != nil {
			return err
		}
		files = append(files, f)
	}
	updates := func(place string) (routes []route) {
		for _, host := range r.hosts {
			routes = append(routes, route{"updater", updater, updater + ".sig", j.Config.App + place + j.Config.Mac.Updater, "darwin-" + host})
		}
		return routes
	}
	public := j.Config.App + "/installers/mac/current/" + j.Config.Mac.Installer
	text, err := json.MarshalIndent(map[string]any{
		"schema": 1, "app": j.Config.App, "version": r.Version, "commit": j.Commit, "platform": "mac",
		"distribution":        map[string]string{"provider": j.Config.Provider},
		"rightReleaseVersion": "right-package-1",
		"checkpoints":         []string{"signed", "sealed"},
		"sealedAt":            time.Now().UTC().Format(time.RFC3339),
		"files":               files,
		"routes": map[r2upload.Tier][]route{
			r2upload.Patch:  append([]route{{Role: "installer", Name: image, Key: public}}, updates("/installers/mac/current/")...),
			r2upload.Update: updates("/updates/mac/current/"),
		},
	}, "", "  ")
	if err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(folder, "release-manifest.json"), append(text, '\n'), 0o644); err != nil {
		return err
	}
	for _, tier := range []r2upload.Tier{r2upload.Patch, r2upload.Update} {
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

// Package model puts model archives in the private bucket that the apps' model servers read.
package model

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

const bucket = "rightapps-updates"

var appName = regexp.MustCompile(`^[a-z][a-z0-9-]{1,40}$`)

// Result says where a model archive is.
type Result struct {
	Status    string `json:"status"` // would-upload, uploaded or already-there
	Bucket    string `json:"bucket"`
	Key       string `json:"key"`
	SHA256    string `json:"sha256"`
	SizeBytes int64  `json:"sizeBytes"`
}

// Upload puts one archive at the key its SHA-256 names, and reads it back. It never replaces an object, and it changes
// nothing a customer sees: that needs the app's model server to name the new key. Without apply it only reads.
func Upload(service *r2upload.Service, app, file, want string, apply bool) (*Result, error) {
	if !appName.MatchString(app) {
		return nil, fmt.Errorf("%q is not an app name", app)
	}
	local, err := os.Open(file)
	if err != nil {
		return nil, err
	}
	defer local.Close()
	sum, size, err := digest(local)
	if err != nil {
		return nil, err
	}
	if sum != want {
		return nil, fmt.Errorf("%s has SHA-256 %s, not %s", file, sum, want)
	}
	result := &Result{Status: "would-upload", Bucket: bucket, SHA256: sum, SizeBytes: size,
		Key: app + "/runtime-artifacts/objects/sha256/" + sum + "/" + filepath.Base(file)}
	there, read, err := service.WriteOnce(bucket, file, r2upload.Object{Key: result.Key, SHA256: sum, SizeBytes: size}, apply)
	if err != nil {
		return nil, err
	}
	switch {
	case there:
		result.Status = "already-there"
	case !apply:
		return result, nil
	default:
		result.Status = "uploaded"
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Minute)
	defer cancel()
	remote, err := service.Client.Do(read.WithContext(ctx))
	if err != nil {
		return nil, err
	}
	defer remote.Body.Close()
	if remote.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("reading %s back: R2 answered %d", result.Key, remote.StatusCode)
	}
	stored, length, err := digest(remote.Body)
	if err != nil {
		return nil, err
	}
	if stored != sum || length != size {
		return nil, fmt.Errorf("%s holds %d bytes with SHA-256 %s, not the file's %d and %s", result.Key, length, stored, size, sum)
	}
	return result, nil
}

func digest(from io.Reader) (string, int64, error) {
	sum := sha256.New()
	size, err := io.Copy(sum, from)
	return hex.EncodeToString(sum.Sum(nil)), size, err
}

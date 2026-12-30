package r2upload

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
)

// modelBucket holds what the apps' model servers hand out against a licence.
const modelBucket = "rightapps-updates"

var modelApp = regexp.MustCompile(`^[a-z][a-z0-9-]{1,40}$`)

// ModelResult says where a model archive is.
type ModelResult struct {
	Status    string `json:"status"` // would-upload, uploaded or already-there
	Bucket    string `json:"bucket"`
	Key       string `json:"key"`
	SHA256    string `json:"sha256"`
	SizeBytes int64  `json:"sizeBytes"`
}

// UploadModel puts one model archive at the key its SHA-256 names, and reads it back. It never replaces an object, and
// it changes nothing a customer sees: that needs the app's model server to name the new key. Without apply it only reads.
func (s *Service) UploadModel(app, file, want string, apply bool) (*ModelResult, error) {
	if !modelApp.MatchString(app) {
		return nil, fmt.Errorf("%q is not an app name", app)
	}
	sum, size, err := fileDigest(file)
	if err != nil {
		return nil, err
	}
	if sum != want {
		return nil, fmt.Errorf("%s has SHA-256 %s, not %s", file, sum, want)
	}
	token, err := s.Token("cloudflare")
	if err != nil {
		return nil, err
	}
	access, err := r2Keys(s.Client, s.Cloudflare, token)
	if err != nil {
		return nil, err
	}
	store := &storage{client: s.Client, endpoint: s.R2, bucket: modelBucket, keys: access, wait: s.Wait}
	object := Object{Key: app + "/runtime-artifacts/objects/sha256/" + sum + "/" + filepath.Base(file), SHA256: sum, SizeBytes: size, Immutable: true, file: file}
	result := &ModelResult{Status: "would-upload", Bucket: modelBucket, Key: object.Key, SHA256: sum, SizeBytes: size}
	there, err := store.etag(object.Key)
	if err != nil {
		return nil, err
	}
	if there == "" {
		if !apply {
			return result, nil
		}
		if err := store.put(object, ""); err != nil {
			return nil, err
		}
		result.Status = "uploaded"
	} else {
		result.Status = "already-there"
	}
	stored, length, err := store.digest(object.Key)
	if err != nil {
		return nil, err
	}
	if stored != sum || length != size {
		return nil, fmt.Errorf("%s holds %d bytes with SHA-256 %s, not the file's %d and %s", object.Key, length, stored, size, sum)
	}
	return result, nil
}

func fileDigest(name string) (string, int64, error) {
	file, err := os.Open(name)
	if err != nil {
		return "", 0, err
	}
	defer file.Close()
	sum := sha256.New()
	size, err := io.Copy(sum, file)
	return hex.EncodeToString(sum.Sum(nil)), size, err
}

// digest reads a whole object back and gives its SHA-256 and length.
func (s *storage) digest(key string) (string, int64, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Minute)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, s.endpoint+"/"+s.bucket+"/"+escapePath(key), nil)
	if err != nil {
		return "", 0, err
	}
	sign(request, hash(nil), "auto", s.keys, time.Now())
	response, err := s.client.Do(request)
	if err != nil {
		return "", 0, err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return "", 0, &statusError{what: "R2", status: response.StatusCode}
	}
	sum := sha256.New()
	size, err := io.Copy(sum, response.Body)
	return hex.EncodeToString(sum.Sum(nil)), size, err
}

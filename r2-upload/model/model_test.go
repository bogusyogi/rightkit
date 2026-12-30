package model

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
)

// bucketServer answers as Cloudflare's token check and as one R2 bucket.
func bucketServer(t *testing.T) (map[string][]byte, *int, *r2upload.Service) {
	t.Helper()
	objects, writes := map[string][]byte{}, 0
	server := httptest.NewServer(http.HandlerFunc(func(out http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/cf/") {
			fmt.Fprint(out, `{"success":true,"result":{"id":"key","status":"active"}}`)
			return
		}
		held, there := objects[r.URL.Path]
		switch {
		case r.Method == http.MethodPut && there && r.Header.Get("If-None-Match") == "*":
			out.WriteHeader(http.StatusPreconditionFailed)
		case r.Method == http.MethodPut:
			objects[r.URL.Path], _ = io.ReadAll(r.Body)
			writes++
		case !there:
			out.WriteHeader(http.StatusNotFound)
		default:
			out.Header().Set("ETag", `"tag"`)
			if r.Method == http.MethodGet {
				_, _ = out.Write(held)
			}
		}
	}))
	t.Cleanup(server.Close)
	return objects, &writes, &r2upload.Service{Client: server.Client(), R2: server.URL + "/r2", Cloudflare: server.URL + "/cf",
		Token: func(string) (string, error) { return "token", nil }, Wait: func(time.Duration) {}}
}

func archive(t *testing.T, text string) (file, sum string) {
	t.Helper()
	file = filepath.Join(t.TempDir(), "model.tar.gz")
	if err := os.WriteFile(file, []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
	digest := sha256.Sum256([]byte(text))
	return file, hex.EncodeToString(digest[:])
}

func TestAnArchiveGoesUpOnceAndIsReadBack(t *testing.T) {
	objects, writes, service := bucketServer(t)
	file, sum := archive(t, "weights")
	for _, step := range []struct {
		apply  bool
		want   string
		writes int
	}{{false, "would-upload", 0}, {true, "uploaded", 1}, {true, "already-there", 1}} {
		got, err := Upload(service, "heardright", file, sum, step.apply)
		if err != nil || got.Status != step.want || *writes != step.writes {
			t.Fatalf("want %+v, got %+v after %d writes, %v", step, got, *writes, err)
		}
		if got.Key != "heardright/runtime-artifacts/objects/sha256/"+sum+"/model.tar.gz" {
			t.Fatal(got.Key)
		}
	}
	for key := range objects {
		objects[key] = []byte("damaged")
	}
	if _, err := Upload(service, "heardright", file, sum, true); err == nil || !strings.Contains(err.Error(), "holds 7 bytes") {
		t.Fatalf("a damaged object passed: %v", err)
	}
	if *writes != 1 {
		t.Fatal("the stored object was replaced")
	}
}

func TestAnArchiveThatIsNotThePinnedOneIsRefused(t *testing.T) {
	_, writes, service := bucketServer(t)
	file, sum := archive(t, "weights")
	for app, pinned := range map[string]string{"heardright": strings.Repeat("0", 64), "../x": sum} {
		if _, err := Upload(service, app, file, pinned, true); err == nil {
			t.Errorf("accepted %s with %s", app, pinned)
		}
	}
	if *writes != 0 {
		t.Fatal("a refused archive was written")
	}
}

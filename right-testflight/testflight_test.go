package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"math/big"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

const version, number, bundle = "1.2", "202612281530", "app.example.ios"

// apple stands in for App Store Connect and its storage: it keeps what it is told and answers from that.
type apple struct {
	t              *testing.T
	server         *httptest.Server
	key            *ecdsa.PrivateKey
	state          string // of the upload; empty when there is none
	hasFile        bool
	stored         []byte
	inGroup        map[string]bool
	reviewed       bool
	brokenParts    int
	calls          []string
	partsLeaveHole bool
}

func newFake(t *testing.T, size int) (*apple, *Apple) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	f := &apple{t: t, key: key, stored: make([]byte, size), inGroup: map[string]bool{}}
	f.server = httptest.NewServer(f)
	t.Cleanup(f.server.Close)
	a := newApple("ABCDEFGHIJ", "00000000-0000-0000-0000-000000000000", key, t.Logf)
	a.api, a.poll, a.patience = f.server.URL, time.Millisecond, 2*time.Second
	a.storage = func(to *url.URL) bool { return strings.HasPrefix(to.String(), f.server.URL+"/storage") }
	return f, a
}

func (f *apple) signedIn(r *http.Request) bool {
	parts := strings.Split(strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer "), ".")
	if len(parts) != 3 {
		return false
	}
	signature, err := base64.RawURLEncoding.DecodeString(parts[2])
	if err != nil || len(signature) != 64 {
		return false
	}
	sum := sha256.Sum256([]byte(parts[0] + "." + parts[1]))
	return ecdsa.Verify(&f.key.PublicKey, sum[:], new(big.Int).SetBytes(signature[:32]), new(big.Int).SetBytes(signature[32:]))
}

func (f *apple) file() map[string]any {
	half := len(f.stored) / 2
	second := half
	if f.partsLeaveHole {
		second++
	}
	operation := func(from, to int) map[string]any {
		return map[string]any{"method": "PUT", "url": fmt.Sprintf("%s/storage?at=%d", f.server.URL, from), "offset": from, "length": to - from}
	}
	return map[string]any{"id": "file1", "attributes": map[string]any{"fileName": "App.ipa", "fileSize": len(f.stored),
		"uploadOperations": []any{operation(second, len(f.stored)), operation(0, half)}}}
}

func (f *apple) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(r.Body)
	if err != nil {
		f.t.Error(err)
	}
	if r.URL.Path == "/storage" {
		if f.brokenParts > 0 {
			f.brokenParts--
			w.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		if r.Header.Get("Authorization") != "" {
			f.t.Error("the sign-in went to the storage")
		}
		var at int
		if _, err := fmt.Sscan(r.URL.Query().Get("at"), &at); err != nil {
			f.t.Error(err)
		}
		copy(f.stored[at:], body)
		return
	}
	if !f.signedIn(r) {
		w.WriteHeader(http.StatusUnauthorized)
		return
	}
	f.calls = append(f.calls, r.Method+" "+r.URL.Path)
	upload := map[string]any{"id": "up1", "attributes": map[string]any{"cfBundleShortVersionString": version, "cfBundleVersion": number, "platform": "IOS", "state": map[string]any{"state": f.state}}}
	var data any
	var included []any
	switch r.Method + " " + r.URL.Path {
	case "GET /v1/apps":
		data = []any{map[string]any{"id": "7", "attributes": map[string]any{"bundleId": bundle}}, map[string]any{"id": "8", "attributes": map[string]any{"bundleId": bundle + ".other"}}}
	case "GET /v1/apps/7/betaGroups":
		data = []any{map[string]any{"id": "in", "attributes": map[string]any{"name": "Internal"}}, map[string]any{"id": "out", "attributes": map[string]any{"name": "Friends"}}}
	case "GET /v1/apps/7/buildUploads":
		data = []any{}
		if f.state != "" {
			data = []any{upload}
		}
	case "POST /v1/buildUploads":
		f.state, data = "AWAITING_UPLOAD", upload
	case "GET /v1/buildUploads/up1":
		data = upload
	case "GET /v1/buildUploads/up1/buildUploadFiles":
		data = []any{}
		if f.hasFile {
			data = []any{f.file()}
		}
	case "POST /v1/buildUploadFiles":
		f.hasFile, data = true, f.file()
	case "PATCH /v1/buildUploadFiles/file1":
		f.state, data = "COMPLETE", f.file()
	case "GET /v1/builds":
		data = []any{map[string]any{"id": "b1", "attributes": map[string]any{"version": number, "processingState": "VALID"},
			"relationships": map[string]any{"preReleaseVersion": map[string]any{"data": map[string]any{"id": "v1"}}}}}
		included = []any{map[string]any{"id": "v1", "attributes": map[string]any{"version": version}}}
	case "GET /v1/betaGroups/in/relationships/builds", "GET /v1/betaGroups/out/relationships/builds":
		data = []any{}
		if f.inGroup[strings.Split(r.URL.Path, "/")[3]] {
			data = []any{map[string]any{"id": "b1"}}
		}
	case "POST /v1/betaGroups/in/relationships/builds", "POST /v1/betaGroups/out/relationships/builds":
		f.inGroup[strings.Split(r.URL.Path, "/")[3]] = true
		w.WriteHeader(http.StatusNoContent)
		return
	case "GET /v1/betaAppReviewSubmissions":
		data = []any{}
		if f.reviewed {
			data = []any{map[string]any{"id": "r1", "attributes": map[string]any{"betaReviewState": "WAITING_FOR_REVIEW"}}}
		}
	case "GET /v1/builds/b1/buildBetaDetail":
		data = map[string]any{"id": "d1", "attributes": map[string]any{"externalBuildState": "READY_FOR_BETA_SUBMISSION"}}
	case "POST /v1/betaAppReviewSubmissions":
		f.reviewed, data = true, map[string]any{"id": "r1"}
	default:
		f.t.Errorf("unexpected %s %s", r.Method, r.URL.Path)
	}
	if err := json.NewEncoder(w).Encode(map[string]any{"data": data, "included": included}); err != nil {
		f.t.Error(err)
	}
}

func finished(t *testing.T, content string, groups ...string) (string, *Build) {
	folder := t.TempDir()
	path := filepath.Join(folder, "App.ipa")
	if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
		t.Fatal(err)
	}
	size, sum, _, err := hashes(path)
	if err != nil {
		t.Fatal(err)
	}
	about, err := json.Marshal(Build{BundleID: bundle, Version: version, Number: number, File: "App.ipa", Size: size, SHA256: sum, Groups: groups, BetaReview: true})
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(folder, buildFile), about, 0o600); err != nil {
		t.Fatal(err)
	}
	b, err := ReadBuild(folder)
	if err != nil {
		t.Fatal(err)
	}
	return folder, b
}

func TestUploadReachesTheGroupsAndRunningItAgainChangesNothing(t *testing.T) {
	const content = "the finished app, in two parts"
	f, a := newFake(t, len(content))
	f.brokenParts = 2
	folder, b := finished(t, content, "*")
	if err := a.Upload(folder, b); err != nil {
		t.Fatal(err)
	}
	if string(f.stored) != content || !f.inGroup["in"] || !f.inGroup["out"] || !f.reviewed {
		t.Fatalf("stored %q, groups %v, reviewed %v", f.stored, f.inGroup, f.reviewed)
	}
	f.calls = nil
	if err := a.Upload(folder, b); err != nil {
		t.Fatal(err)
	}
	if slices.ContainsFunc(f.calls, func(call string) bool { return !strings.HasPrefix(call, "GET ") }) {
		t.Fatalf("the second run changed something: %v", f.calls)
	}
}

func TestUploadGoesOnAfterItStopped(t *testing.T) {
	const content = "the finished app"
	f, a := newFake(t, len(content))
	f.state, f.hasFile = "AWAITING_UPLOAD", true
	folder, b := finished(t, content, "Internal")
	if err := a.Upload(folder, b); err != nil {
		t.Fatal(err)
	}
	if string(f.stored) != content || slices.Contains(f.calls, "POST /v1/buildUploads") || f.inGroup["out"] {
		t.Fatalf("stored %q, calls %v", f.stored, f.calls)
	}
}

func TestUploadStopsBeforeSending(t *testing.T) {
	const content = "the finished app"
	for name, change := range map[string]func(*apple, *Apple, *Build){
		"unknown group":      func(_ *apple, _ *Apple, b *Build) { b.Groups = []string{"Nobody"} },
		"other storage":      func(_ *apple, a *Apple, _ *Build) { a.storage = appleStorage },
		"parts leave a hole": func(f *apple, _ *Apple, _ *Build) { f.partsLeaveHole = true },
		"refused before":     func(f *apple, _ *Apple, _ *Build) { f.state = "FAILED" },
		"wrong key": func(_ *apple, a *Apple, _ *Build) {
			a.key, _ = ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		},
	} {
		t.Run(name, func(t *testing.T) {
			f, a := newFake(t, len(content))
			folder, b := finished(t, content, "Internal")
			change(f, a, b)
			if err := a.Upload(folder, b); err == nil {
				t.Fatal("it went ahead")
			}
			if strings.Trim(string(f.stored), "\x00") != "" || len(f.inGroup) != 0 {
				t.Fatalf("stored %q, groups %v", f.stored, f.inGroup)
			}
		})
	}
}

func TestOnlyApplesStorageIsStorage(t *testing.T) {
	for address, want := range map[string]bool{
		"https://store-030.blobstore.apple.com/p":       true,
		"https://x.object-storage.apple.com/p":          true,
		"http://store-030.blobstore.apple.com/p":        false,
		"https://blobstore.apple.com.example.com/p":     false,
		"https://evilblobstore.apple.com/p":             false,
		"https://me:secret@store.blobstore.apple.com/p": false,
	} {
		to, err := url.Parse(address)
		if err != nil {
			t.Fatal(err)
		}
		if appleStorage(to) != want {
			t.Errorf("%s: %v", address, !want)
		}
	}
}

func TestReadBuildRefusesAChangedFile(t *testing.T) {
	folder, _ := finished(t, "the finished app", "*")
	if err := os.WriteFile(filepath.Join(folder, "App.ipa"), []byte("another app here"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadBuild(folder); err == nil {
		t.Fatal("a changed file was accepted")
	}
}

func TestSwiftMacrosRunOnlyAtTheirCommit(t *testing.T) {
	resolved := []byte(`{"pins":[{"identity":"swift-dependencies","state":{"revision":"abc"}}]}`)
	if err := checkPins(resolved, map[string]string{"swift-dependencies": "abc"}); err != nil {
		t.Fatal(err)
	}
	for _, want := range []map[string]string{{"swift-dependencies": "def"}, {"swift-other": "abc"}, {"swift-other": ""}} {
		if checkPins(resolved, want) == nil {
			t.Errorf("%v was trusted", want)
		}
	}
}

func TestAReleaseIsNotOpenToADebugger(t *testing.T) {
	if err := checkRights(map[string]any{"aps-environment": "production", "get-task-allow": false}); err != nil {
		t.Fatal(err)
	}
	if checkRights(map[string]any{"get-task-allow": true}) == nil || checkRights(map[string]any{"aps-environment": "development"}) == nil {
		t.Fatal("a development app was accepted")
	}
}

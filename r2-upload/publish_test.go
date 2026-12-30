package r2upload

import (
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

// world is R2, Cloudflare and the update service in one server, with the rules they apply.
type world struct {
	sync.Mutex
	*httptest.Server
	objects map[string][]byte
	parts   map[string][]byte
	tags    map[string]string
	version map[Tier]string
	latest  map[string]any
	writes  []string
	fail    func(r *http.Request) int // a status to answer instead, before anything is done
	lose    func(r *http.Request) bool
	posts   int
}

func newWorld(t *testing.T) (*world, *Service) {
	w := &world{objects: map[string][]byte{}, parts: map[string][]byte{}, tags: map[string]string{}, version: map[Tier]string{}}
	w.Server = httptest.NewServer(w)
	t.Cleanup(w.Close)
	return w, &Service{Client: w.Client(), R2: w.URL + "/r2", Cloudflare: w.URL + "/cf", API: w.URL + "/api", Public: w.URL + "/public",
		Token: func(name string) (string, error) { return name + "-token", nil }, Wait: func(time.Duration) {},
		Verify: func(*Plan) error { return nil }} // the fixtures are not signed; verify_test.go checks that part
}

func (w *world) ServeHTTP(out http.ResponseWriter, r *http.Request) {
	w.Lock()
	defer w.Unlock()
	body, _ := io.ReadAll(r.Body)
	if w.fail != nil {
		if status := w.fail(r); status != 0 {
			out.WriteHeader(status)
			return
		}
	}
	path := r.URL.Path
	switch {
	case strings.HasPrefix(path, "/cf/"):
		fmt.Fprint(out, `{"success":true,"result":{"id":"key","status":"active"}}`)
	case strings.HasPrefix(path, "/public/"):
		w.get(out, publicBucket+"/"+strings.TrimPrefix(path, "/public/"))
	case strings.HasPrefix(path, "/r2/"):
		if !strings.Contains(r.Header.Get("Authorization"), "Credential=key/") || r.Header.Get("X-Amz-Content-Sha256") != hash(body) {
			out.WriteHeader(http.StatusForbidden)
			return
		}
		w.r2(out, r, strings.TrimPrefix(path, "/r2/"), body)
	case strings.HasSuffix(path, "/status.json"):
		status := map[string]any{"schema": 1, "platform": "darwin", "patchVersion": nil, "updateVersion": nil}
		for tier, version := range w.version {
			status[string(tier)+"Version"] = version
		}
		_ = json.NewEncoder(out).Encode(status)
	case strings.HasSuffix(path, "/latest.json"):
		if w.latest == nil {
			out.WriteHeader(http.StatusNoContent)
			return
		}
		_ = json.NewEncoder(out).Encode(w.latest)
	case r.Method == http.MethodPost:
		w.posts++
		var got registration
		if json.Unmarshal(body, &got) != nil || r.Header.Get("Authorization") != "Bearer release-token" {
			out.WriteHeader(http.StatusBadRequest)
			return
		}
		w.version[got.Manifest.Tier] = got.Version
		if got.Manifest.Tier == Patch {
			w.latest = map[string]any{"tier": "patch", "version": got.Version, "platforms": got.Manifest.Platforms}
		}
		fmt.Fprint(out, `{"id":"release-1"}`)
	}
}

func (w *world) get(out http.ResponseWriter, key string) {
	if body, ok := w.objects[key]; ok {
		_, _ = out.Write(body)
		return
	}
	out.WriteHeader(http.StatusNotFound)
}

func (w *world) r2(out http.ResponseWriter, r *http.Request, key string, body []byte) {
	refuse := (r.Header.Get("If-None-Match") == "*" && w.tags[key] != "") || (r.Header.Get("If-Match") != "" && r.Header.Get("If-Match") != w.tags[key])
	upload := r.URL.Query().Get("uploadId")
	switch {
	case r.Method == http.MethodHead:
		if w.tags[key] == "" {
			out.WriteHeader(http.StatusNotFound)
			return
		}
		out.Header().Set("ETag", w.tags[key])
	case r.Method == http.MethodGet:
		w.get(out, key)
	case refuse:
		out.WriteHeader(http.StatusPreconditionFailed)
		fmt.Fprint(out, `<Error><Code>PreconditionFailed</Code></Error>`)
		return
	case r.URL.Query().Has("uploads"):
		fmt.Fprint(out, `<InitiateMultipartUploadResult><UploadId>a/b+c</UploadId></InitiateMultipartUploadResult>`)
	case r.Method == http.MethodPut && upload == "a/b+c":
		w.parts[key] = append(w.parts[key], body...)
		out.Header().Set("ETag", `"part"`)
	case r.Method == http.MethodPut:
		w.store(key, body)
	case r.Method == http.MethodPost && upload == "a/b+c":
		var done struct {
			XMLName xml.Name `xml:"CompleteMultipartUpload"`
			Part    []uploadedPart
		}
		if xml.Unmarshal(body, &done) != nil || len(done.Part) == 0 || done.Part[0].ETag != `"part"` {
			out.WriteHeader(http.StatusBadRequest)
			return
		}
		w.store(key, w.parts[key])
	}
	if w.lose != nil && w.lose(r) {
		panic(http.ErrAbortHandler) // it was done, but the answer never arrives
	}
}

func (w *world) store(key string, body []byte) {
	file, _ := os.CreateTemp("", "r2-fake-")
	defer os.Remove(file.Name())
	_, _ = file.Write(body)
	file.Close()
	w.objects[key] = body
	w.tags[key], _ = fingerprint(file.Name(), sealedFile{SHA256: hash(body), SizeBytes: int64(len(body))})
	w.writes = append(w.writes, key)
}

func plan(t *testing.T, version string, tier Tier) *Plan {
	t.Helper()
	p, err := NewPlan(sealed(t, version, append(program[:len(program):len(program)], version...), nil), tier, "", now)
	if err != nil {
		t.Fatal(err)
	}
	return p
}

func publish(t *testing.T, s *Service, p *Plan, apply bool, want string) *Result {
	t.Helper()
	result, err := s.Publish(p, apply)
	if err != nil || result.Status != want {
		t.Fatalf("want %s, got %+v, %v", want, result, err)
	}
	return result
}

func TestPublishThenAgainThenTheNextVersion(t *testing.T) {
	w, s := newWorld(t)
	first := plan(t, "1.0.0", Patch)
	if dry := publish(t, s, first, false, "would-publish"); len(dry.Upload) != 3 || len(w.writes)+w.posts != 0 {
		t.Fatalf("a dry run changed something: %v %v", dry, w.writes)
	}
	if done := publish(t, s, first, true, "published"); done.ID != "release-1" || w.posts != 1 {
		t.Fatalf("%+v, %d registrations", done, w.posts)
	}
	publish(t, s, first, true, "already-published")
	if w.posts != 1 || len(w.writes) != 3 {
		t.Fatal("the second run repeated work")
	}
	publish(t, s, plan(t, "1.0.1", Patch), true, "published")
	publish(t, s, plan(t, "1.0.1", Update), true, "published")
	if w.objects[gatedBucket+"/demo/updates/mac/current/App.app.tar.gz"] == nil {
		t.Fatal("an update goes to the private bucket")
	}
	_, err := s.Publish(first, true)
	refused(t, err, "1.0.0 is not newer")
}

func TestQACodeStopsBeforeAnyRequest(t *testing.T) {
	w, s := newWorld(t)
	w.fail = func(r *http.Request) int { t.Errorf("a request was made: %s", r.URL); return 500 }
	p, err := NewPlan(sealed(t, "1.0.0", append(program[:len(program):len(program)], qaCode[1].text[0]...), nil), Patch, "", now)
	if err != nil {
		t.Fatal(err)
	}
	_, err = s.Publish(p, true)
	refused(t, err, "private dev entry point")
}

func TestALiveVersionIsNeverReplaced(t *testing.T) {
	w, s := newWorld(t)
	publish(t, s, plan(t, "1.0.0", Patch), true, "published")
	other, err := NewPlan(sealed(t, "1.0.0", append(program[:len(program):len(program)], "other"...), nil), Patch, "", now)
	if err != nil {
		t.Fatal(err)
	}
	_, err = s.Publish(other, true)
	refused(t, err, "already live with different files")
	if len(w.writes) != 3 {
		t.Fatal("it wrote")
	}
}

func TestAFailedRunIsFinishedByTheNextOne(t *testing.T) {
	for name, broken := range map[string]func(*http.Request) bool{
		"the second file": func(r *http.Request) bool {
			return r.Method == http.MethodPut && strings.Contains(r.URL.Path, "current/App.zip")
		},
		"the registration": func(r *http.Request) bool { return strings.HasPrefix(r.URL.Path, "/api/v1/admin") },
	} {
		w, s := newWorld(t)
		p := plan(t, "1.0.0", Patch)
		w.fail = func(r *http.Request) int {
			if broken(r) {
				return http.StatusServiceUnavailable
			}
			return 0
		}
		_, err := s.Publish(p, true)
		refused(t, err, "run the same command again")
		if w.version[Patch] != "" {
			t.Fatalf("%s: customers were offered a release that is not whole", name)
		}
		w.fail = nil
		publish(t, s, p, true, "published")
		if len(w.writes) != 3 {
			t.Fatalf("%s: wrote %v", name, w.writes)
		}
	}
}

func TestALostAnswerIsNotAFailure(t *testing.T) {
	w, s := newWorld(t)
	lost := false
	w.lose = func(r *http.Request) bool {
		if lost || r.Method != http.MethodPut {
			return false
		}
		lost = true
		return true
	}
	publish(t, s, plan(t, "1.0.0", Patch), true, "published")
}

func TestAnotherWriterWins(t *testing.T) {
	w, s := newWorld(t)
	w.fail = func(r *http.Request) int {
		if r.Method == http.MethodPut {
			key := strings.TrimPrefix(r.URL.Path, "/r2/")
			if w.tags[key] == "" {
				w.store(key, []byte("somebody else's"))
			}
		}
		return 0
	}
	_, err := s.Publish(plan(t, "1.0.0", Patch), true)
	refused(t, err, "PreconditionFailed")
	if w.posts != 0 {
		t.Fatal("it registered")
	}
}

func TestALargeFileGoesUpInParts(t *testing.T) {
	_, s := newWorld(t)
	path := filepath.Join(t.TempDir(), "large")
	body := make([]byte, multipartFrom+5)
	copy(body[partBytes-3:], "across a part")
	if err := os.WriteFile(path, body, 0o600); err != nil {
		t.Fatal(err)
	}
	o := Object{Key: "demo/large+file", SHA256: hash(body), SizeBytes: int64(len(body)), file: path}
	var err error
	if o.etag, err = fingerprint(path, sealedFile{SHA256: o.SHA256, SizeBytes: o.SizeBytes}); err != nil || !strings.HasSuffix(o.etag, `-4"`) {
		t.Fatal(o.etag, err)
	}
	store := &storage{client: s.Client, endpoint: s.R2, bucket: publicBucket, keys: keys{"key", "secret"}, wait: s.Wait}
	if err := store.put(o, ""); err != nil {
		t.Fatal(err)
	}
	if tag, err := store.etag(o.Key); tag != o.etag || err != nil {
		t.Fatal(tag, err)
	}
}

func TestAMissingReleaseTokenStopsBeforeTheUpload(t *testing.T) {
	w, s := newWorld(t)
	s.Token = func(name string) (string, error) {
		if name == "release" {
			return "", errors.New("no release token")
		}
		return "x", nil
	}
	_, err := s.Publish(plan(t, "1.0.0", Patch), true)
	refused(t, err, "no release token")
	if len(w.writes) != 0 {
		t.Fatal("it uploaded first")
	}
}

// A CI runner has no keychain: the secret comes in the environment, and a missing one is named without its value.
func TestTokenFromTheEnvironment(t *testing.T) {
	tokens["test"] = token{keychain: []string{"right-upload-test-does-not-exist"}, file: "right-upload-test.token", env: "RIGHT_UPLOAD_TEST"}
	defer delete(tokens, "test")
	t.Setenv("RIGHT_UPLOAD_TEST", " \n")
	_, err := ReadToken("test")
	refused(t, err, "RIGHT_UPLOAD_TEST")
	t.Setenv("RIGHT_UPLOAD_TEST", " value\n")
	if got, err := ReadToken("test"); got != "value" || err != nil {
		t.Fatal(err)
	}
}

// The value is what signRequest in the retired Node tool's r2-s3-multipart.mjs gives for the same request: that code has uploaded every
// release so far, so the two must agree.
func TestSignature(t *testing.T) {
	r, err := http.NewRequest(http.MethodPut, "https://example.test/bucket/"+escapePath("demo/a+b.zip")+"?partNumber=2&uploadId="+escape("a/b+c"), nil)
	if err != nil {
		t.Fatal(err)
	}
	r.Header.Set("If-Match", `"tag"`)
	sign(r, strings.Repeat("0", 64), "auto", keys{"key", "secret"}, time.Date(2026, 12, 27, 15, 0, 0, 0, time.UTC))
	if got := r.Header.Get("Authorization"); !strings.HasSuffix(got, "Signature=7c519ebac4c59174978ed8b528743b0f9fd7561f383c68f0bc52a76ee591c845") {
		t.Fatal(got)
	}
}

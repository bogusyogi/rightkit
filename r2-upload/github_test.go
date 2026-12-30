package r2upload

import (
	"encoding/json"
	"errors"
	"fmt"
	"maps"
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

const (
	repo   = "Orthic-Labs/demo"
	commit = "0123456789abcdef0123456789abcdef01234567"
)

// hub stands in for GitHub: gh changes it, and a customer downloads from it.
type hub struct {
	releases []*hubRelease
	calls    []string
	fail     string // the gh command that fails, before it does anything
	commits  []string
}

type hubRelease struct {
	tag, commit string
	draft       bool
	files       map[string][]byte
}

func (h *hub) find(tag string) *hubRelease {
	for _, r := range h.releases {
		if r.tag == tag {
			return r
		}
	}
	return nil
}

func (h *hub) gh(args ...string) ([]byte, error) {
	command := strings.Join(args[:2], " ")
	if h.fail != "" && strings.HasPrefix(command, h.fail) {
		return nil, errors.New("gh failed")
	}
	if args[0] == "api" && strings.Contains(args[1], "/commits/") {
		if !slices.Contains(h.commits, args[1][strings.LastIndex(args[1], "/")+1:]) {
			return nil, errors.New("HTTP 422")
		}
		return []byte(commit), nil
	}
	if args[0] == "api" {
		list := []map[string]any{}
		for _, r := range h.releases {
			assets := []map[string]string{}
			for name, body := range r.files {
				assets = append(assets, map[string]string{"name": name, "digest": "sha256:" + hash(body)})
			}
			list = append(list, map[string]any{"tag_name": r.tag, "target_commitish": r.commit, "draft": r.draft, "assets": assets})
		}
		return json.Marshal(list)
	}
	h.calls = append(h.calls, args[1])
	r := h.find(args[2])
	switch args[1] {
	case "create":
		h.releases = append(h.releases, &hubRelease{tag: args[2], commit: args[slices.Index(args, "--target")+1], draft: slices.Contains(args, "--draft"), files: map[string][]byte{}})
	case "upload":
		for _, path := range args[slices.Index(args, "--clobber")+1:] {
			body, err := os.ReadFile(path)
			if err != nil {
				return nil, err
			}
			r.files[filepath.Base(path)] = body
		}
	case "download":
		return r.files[args[slices.Index(args, "--pattern")+1]], nil
	case "edit":
		r.draft = !slices.Contains(args, "--draft=false")
	}
	return nil, nil
}

func (h *hub) ServeHTTP(out http.ResponseWriter, r *http.Request) {
	path := strings.TrimPrefix(r.URL.Path, "/"+repo+"/releases/")
	var from *hubRelease
	name, latest := strings.CutPrefix(path, "latest/download/")
	if latest {
		for _, one := range h.releases {
			if !one.draft {
				from = one
			}
		}
	} else if tag, file, ok := strings.Cut(strings.TrimPrefix(path, "download/"), "/"); ok {
		from, name = h.find(tag), file
	}
	if from == nil || from.draft || from.files[name] == nil {
		out.WriteHeader(http.StatusNotFound)
		return
	}
	_, _ = out.Write(from.files[name])
}

func newHub(t *testing.T) (*hub, *Service) {
	h := &hub{commits: []string{commit}}
	server := httptest.NewServer(h)
	t.Cleanup(server.Close)
	return h, &Service{Client: server.Client(), GitHub: server.URL + "/", GH: h.gh, Wait: func(time.Duration) {},
		Verify: func(*Plan) error { return nil }, // the fixtures are not signed
		Token: func(name string) (string, error) {
			return "", fmt.Errorf("a release on GitHub asked for the %s token", name)
		}}
}

// onGitHub is the plan of one system's package of a public app.
func onGitHub(t *testing.T, version, system string, systems ...string) *Plan {
	t.Helper()
	plan, err := NewPlan(sealed(t, version, program, func(m map[string]any) {
		m["commit"] = commit
		m["distribution"] = map[string]any{"provider": "github-releases", "repository": repo, "systems": systems}
		if system == "windows" {
			m["platform"] = "win"
			routes := m["routes"].(map[string]any)["patch"].([]any)
			routes[0].(map[string]any)["platform"] = "windows-x86_64"
			for i, name := range []string{"Setup.zip", "Setup-installer.zip"} {
				route := routes[i].(map[string]any)
				route["key"] = "demo/installers/windows/current/" + name
				delete(route, "versionedKey")
			}
		}
	}), Patch, "What changed", now)
	if err != nil {
		t.Fatal(err)
	}
	return plan
}

func TestGitHubReleaseGoesPublicWhenEverySystemIsIn(t *testing.T) {
	h, s := newHub(t)
	mac, windows := onGitHub(t, "1.2.3", "darwin", "darwin", "windows"), onGitHub(t, "1.2.3", "windows", "darwin", "windows")

	result, err := s.Publish(mac, false)
	if err != nil || result.Status != "would-publish" || len(result.Upload) != 2 || len(h.calls) != 0 {
		t.Fatalf("a dry run: %+v, %v, gh %v", result, err, h.calls)
	}
	result, err = s.Publish(mac, true)
	if err != nil || result.Status != "draft, waiting for windows" || !h.find("v1.2.3").draft {
		t.Fatalf("the Mac half: %+v, %v", result, err)
	}
	result, err = s.Publish(windows, true)
	if err != nil || result.Status != "published" || h.find("v1.2.3").draft {
		t.Fatalf("the Windows half: %+v, %v", result, err)
	}
	files := slices.Sorted(maps.Keys(h.find("v1.2.3").files))
	if want := []string{"App.app.tar.gz", "App.zip", "Setup-installer.zip", "Setup.zip", "latest.json"}; !slices.Equal(files, want) {
		t.Fatalf("the release holds %v, not %v", files, want)
	}
	var latest updaterManifest
	if err := json.Unmarshal(h.find("v1.2.3").files[latestJSON], &latest); err != nil {
		t.Fatal(err)
	}
	want := updaterForHost{"signature of 1.2.3", "https://github.com/" + repo + "/releases/download/v1.2.3/App.app.tar.gz"}
	if latest.Version != "1.2.3" || latest.Tier != Patch || latest.Notes != "What changed" || len(latest.Platforms) != 2 || latest.Platforms["darwin-aarch64"] != want {
		t.Fatalf("latest.json: %+v", latest)
	}
	before := len(h.calls)
	result, err = s.Publish(mac, true)
	if err != nil || result.Status != "already-published" || len(h.calls) != before {
		t.Fatalf("again: %+v, %v", result, err)
	}
}

func TestGitHubReleaseIsFinishedAfterAFailure(t *testing.T) {
	for _, step := range []string{"release create", "release upload", "release edit"} {
		h, s := newHub(t)
		plan := onGitHub(t, "1.2.3", "darwin", "darwin")
		h.fail = step
		if _, err := s.Publish(plan, true); err == nil {
			t.Fatalf("%s failed and nobody was told", step)
		}
		if r := h.find("v1.2.3"); r != nil && !r.draft {
			t.Fatalf("%s failed, but the release is public", step)
		}
		h.fail = ""
		if result, err := s.Publish(plan, true); err != nil || result.Status != "published" {
			t.Fatalf("after %s failed: %+v, %v", step, result, err)
		}
	}
}

func TestGitHubReleaseRefusals(t *testing.T) {
	public := func(tag, file string) func(*hub) {
		return func(h *hub) {
			h.releases = append(h.releases, &hubRelease{tag: tag, commit: commit, files: map[string][]byte{"App.zip": []byte(file)}})
		}
	}
	for want, arrange := range map[string]func(*hub){
		"1.2.4 is live; 1.2.3 is not newer": public("v1.2.4", ""),
		"already live with different files": public("v1.2.3", "other"),
		"is not in " + repo:                 func(h *hub) { h.commits = nil },
		"was built from":                    func(h *hub) { h.releases = []*hubRelease{{tag: "v1.2.3", commit: "other", draft: true}} },
		"has two releases named v1.2.3": func(h *hub) {
			h.releases = []*hubRelease{{tag: "v1.2.3", commit: commit, draft: true}, {tag: "v1.2.3", commit: commit, draft: true}}
		},
	} {
		h, s := newHub(t)
		arrange(h)
		_, err := s.Publish(onGitHub(t, "1.2.3", "darwin", "darwin"), true)
		refused(t, err, want)
		if len(h.calls) != 0 {
			t.Fatalf("%q was refused after gh %v", want, h.calls)
		}
	}
	// The built app waits in a draft of its own, for release-app; it is not a version.
	h, s := newHub(t)
	h.releases = []*hubRelease{{tag: "built-" + commit, commit: commit, draft: true}}
	if result, err := s.Publish(onGitHub(t, "1.2.3", "darwin", "darwin"), true); err != nil || result.Status != "published" {
		t.Fatalf("%+v, %v", result, err)
	}
}

func TestQACodeNeverReachesGitHub(t *testing.T) {
	h, s := newHub(t)
	plan, err := NewPlan(sealed(t, "1.2.3", append(slices.Clone(program), qaCode[0].text[0]...), func(m map[string]any) {
		m["commit"] = commit
		m["distribution"] = map[string]any{"provider": "github-releases", "repository": repo, "systems": []string{"darwin"}}
	}), Patch, "", now)
	if err != nil {
		t.Fatal(err)
	}
	_, err = s.Publish(plan, true)
	refused(t, err, "QA control server")
	if len(h.releases) != 0 {
		t.Fatal("something reached GitHub")
	}
}

func TestPrivateEntryStopsBeforeGitHub(t *testing.T) {
	h, s := newHub(t)
	p, err := NewPlan(sealed(t, "1.2.3", append(slices.Clone(program), "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT"...), func(m map[string]any) {
		m["commit"] = commit
		m["distribution"] = map[string]any{"provider": "github-releases", "repository": repo, "systems": []string{"darwin"}}
	}), Patch, "", now)
	if err != nil {
		t.Fatal(err)
	}
	_, err = s.Publish(p, true)
	refused(t, err, "private dev entry point")
	if len(h.releases) != 0 {
		t.Fatal("unexpected GitHub change")
	}
}

func TestDownloadsFollowOnlyGitHubsOwnRedirects(t *testing.T) {
	for address, allowed := range map[string]bool{
		"https://release-assets.githubusercontent.com/file": true,
		"https://github.com/other":                          true,
		"http://release-assets.githubusercontent.com/file":  false,
		"https://githubusercontent.com.example.com/file":    false,
		"https://example.com/file":                          false,
	} {
		for from, public := range map[string]bool{"https://github.com/a": true, apiOrigin + "/a": false} {
			start, _ := url.Parse(from)
			to, _ := url.Parse(address)
			if got := followGitHub(&http.Request{URL: to}, []*http.Request{{URL: start}}) == nil; got != (allowed && public) {
				t.Errorf("from %s to %s: followed is %v", from, address, got)
			}
		}
	}
}

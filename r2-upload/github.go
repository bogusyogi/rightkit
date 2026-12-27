package r2upload

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"
)

// A public app is released on GitHub: its packages are the files of the release v<version>, and latest.json, one of those files, is what
// installed apps read. The Mac and Windows packages come from different machines, so the release stays a draft, which customers do not see,
// until every system the app is made for is in it.
const (
	gitHub     = "https://github.com/"
	latestJSON = "latest.json"
)

var repositoryName = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9][A-Za-z0-9._-]*$`)

// toGitHub turns the plan of a patch for R2 into one for GitHub: the same files, named as customers download them.
func (plan *Plan) toGitHub(repository, commit string, systems []string) error {
	switch {
	case !repositoryName.MatchString(repository):
		return fmt.Errorf("the GitHub repository %q is not owner/name", repository)
	case plan.Tier != Patch:
		return errors.New("everything on GitHub is public, so its tier is patch")
	case len(commit) != 40:
		return errors.New("the package does not say which commit it was built from")
	case plan.Body == nil:
		return errors.New("the package has no updater file")
	case !slices.Contains(systems, plan.Body.Platform):
		return fmt.Errorf("the app is made for %v, not for %s", systems, plan.Body.Platform)
	}
	plan.Repository, plan.Commit, plan.Systems, plan.Bucket, plan.Route = repository, commit, systems, "", ""
	plan.Objects = slices.DeleteFunc(plan.Objects, func(o Object) bool { return o.Immutable })
	for i, o := range plan.Objects {
		plan.Objects[i].Key = o.Key[strings.LastIndex(o.Key, "/")+1:]
	}
	for host, one := range plan.Body.Manifest.Platforms {
		one.URL = gitHub + repository + "/releases/download/v" + plan.Version + one.URL[strings.LastIndex(one.URL, "/"):]
		plan.Body.Manifest.Platforms[host] = one
	}
	return nil
}

type gitHubRelease struct {
	Tag        string        `json:"tag_name"`
	Commit     string        `json:"target_commitish"`
	Draft      bool          `json:"draft"`
	Prerelease bool          `json:"prerelease"`
	Assets     []gitHubAsset `json:"assets"`
}

type gitHubAsset struct {
	Name   string `json:"name"`
	Digest string `json:"digest"`
}

// differs lists the packaged files that the release does not hold byte for byte.
func (r *gitHubRelease) differs(plan *Plan) []string {
	out := []string{}
	for _, object := range plan.Objects {
		held := false
		for _, asset := range r.Assets {
			held = held || (asset.Name == object.Key && asset.Digest == "sha256:"+object.SHA256)
		}
		if !held {
			out = append(out, object.Key)
		}
	}
	return out
}

func (s *Service) publishGitHub(plan *Plan, apply bool) (*Result, error) {
	tag := "v" + plan.Version
	release, err := s.gitHubRelease(plan)
	if err != nil {
		return nil, err
	}
	if release == nil {
		// GitHub makes the tag only when the release goes public, which is too late to learn that it does not have the commit.
		if _, err := s.GH("api", "repos/"+plan.Repository+"/commits/"+plan.Commit, "--jq", ".sha"); err != nil {
			return nil, fmt.Errorf("commit %s is not in %s: %w", plan.Commit, plan.Repository, err)
		}
		release = &gitHubRelease{Commit: plan.Commit}
	}
	result := &Result{Status: "would-publish", Upload: release.differs(plan)}
	switch {
	case release.Tag != "" && !release.Draft && len(result.Upload) > 0:
		return nil, fmt.Errorf("%s %s is already live with different files; release a new version instead", plan.App, plan.Version)
	case release.Tag != "" && !release.Draft:
		result.Status = "already-published"
		return result, s.checkGitHubDownloads(plan)
	case release.Commit != plan.Commit:
		return nil, fmt.Errorf("the draft of %s was built from %s, this package from %s", tag, release.Commit, plan.Commit)
	case !apply:
		return result, nil
	}
	if release.Tag == "" {
		if _, err := s.GH("release", "create", tag, "-R", plan.Repository, "--draft", "--target", plan.Commit, "--title", plan.App+" "+plan.Version, "--notes", plan.Body.Manifest.Notes); err != nil {
			return nil, err
		}
	}
	waiting, err := s.fillDraft(plan, tag, result.Upload)
	if err != nil {
		return nil, fmt.Errorf("nothing is public yet; run the same command again: %w", err)
	}
	if len(waiting) > 0 {
		result.Status = "draft, waiting for " + strings.Join(waiting, " and ")
		return result, nil
	}
	if _, err := s.GH("release", "edit", tag, "-R", plan.Repository, "--draft=false", "--latest"); err != nil {
		return nil, err
	}
	result.Status = "published"
	return result, s.checkGitHubDownloads(plan)
}

// gitHubRelease finds this version's release, a draft included, and refuses to go behind a newer public one.
func (s *Service) gitHubRelease(plan *Plan) (*gitHubRelease, error) {
	text, err := s.GH("api", "repos/"+plan.Repository+"/releases?per_page=100")
	if err != nil {
		return nil, err
	}
	var all []gitHubRelease
	if err := json.Unmarshal(text, &all); err != nil {
		return nil, fmt.Errorf("GitHub's list of releases: %w", err)
	}
	var found *gitHubRelease
	for i, one := range all {
		version, ok := strings.CutPrefix(one.Tag, "v")
		if !ok || !versionText.MatchString(version) {
			continue
		}
		if version == plan.Version {
			if found != nil {
				return nil, fmt.Errorf("%s has two releases named %s; delete the wrong draft", plan.Repository, one.Tag)
			}
			found = &all[i]
		} else if !one.Draft && !one.Prerelease && !older(version, plan.Version) {
			return nil, fmt.Errorf("%s %s is live; %s is not newer", plan.App, version, plan.Version)
		}
	}
	return found, nil
}

// draft reads the draft back. GitHub's list can be a few seconds behind.
func (s *Service) draft(plan *Plan) (*gitHubRelease, error) {
	for range 5 {
		if release, err := s.gitHubRelease(plan); err != nil || release != nil {
			return release, err
		}
		s.Wait(2 * time.Second)
	}
	return nil, errors.New("GitHub does not show the draft")
}

// fillDraft puts this system's files in the draft and its entry in latest.json, and says which systems are still missing.
func (s *Service) fillDraft(plan *Plan, tag string, upload []string) ([]string, error) {
	folder, err := os.MkdirTemp("", "right-upload-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(folder)
	put := []string{"release", "upload", tag, "-R", plan.Repository, "--clobber"}
	for _, object := range plan.Objects {
		if slices.Contains(upload, object.Key) {
			// GitHub names a file after the one it is given.
			if err := copyFile(object.file, filepath.Join(folder, object.Key)); err != nil {
				return nil, err
			}
			put = append(put, filepath.Join(folder, object.Key))
		}
	}
	latest := plan.Body.Manifest
	latest.Platforms = map[string]updaterForHost{}
	release, err := s.draft(plan)
	if err != nil {
		return nil, err
	}
	if slices.ContainsFunc(release.Assets, func(a gitHubAsset) bool { return a.Name == latestJSON }) {
		text, err := s.GH("release", "download", tag, "-R", plan.Repository, "--pattern", latestJSON, "--output", "-")
		var before updaterManifest
		if err == nil {
			err = json.Unmarshal(text, &before)
		}
		if err != nil || before.Version != plan.Version {
			return nil, fmt.Errorf("the draft's %s is not this version's: %v", latestJSON, err)
		}
		latest.Platforms = before.Platforms
	}
	for host, one := range plan.Body.Manifest.Platforms {
		latest.Platforms[host] = one
	}
	text, err := json.MarshalIndent(latest, "", "  ")
	if err != nil {
		return nil, err
	}
	if err := os.WriteFile(filepath.Join(folder, latestJSON), text, 0o600); err != nil {
		return nil, err
	}
	if _, err := s.GH(append(put, filepath.Join(folder, latestJSON))...); err != nil {
		return nil, err
	}
	// What GitHub holds decides, not its answer. The other system may have written latest.json in the meantime.
	whole := *plan
	whole.Objects = append(slices.Clone(plan.Objects), Object{Key: latestJSON, SHA256: hash(text)})
	if release, err = s.draft(plan); err != nil {
		return nil, err
	}
	if wrong := release.differs(&whole); len(wrong) > 0 {
		return nil, fmt.Errorf("the draft does not hold the packaged %s", strings.Join(wrong, ", "))
	}
	waiting := []string{}
	for _, system := range plan.Systems {
		ready := false
		for host := range latest.Platforms {
			ready = ready || strings.HasPrefix(host, system+"-")
		}
		if !ready {
			waiting = append(waiting, system)
		}
	}
	return waiting, nil
}

// checkGitHubDownloads fetches the release the way a customer and an installed app do.
func (s *Service) checkGitHubDownloads(plan *Plan) error {
	base := s.GitHub + plan.Repository + "/releases/"
	for _, object := range plan.Objects {
		if err := s.checkDownloadAt(base+"download/v"+plan.Version+"/"+object.Key, object.SHA256); err != nil {
			return fmt.Errorf("the public download of %s is wrong: %w", object.Key, err)
		}
	}
	var latest updaterManifest
	if err := getJSON(s.Client, base+"latest/download/"+latestJSON, "", &latest); err != nil {
		return err
	}
	for host, one := range plan.Body.Manifest.Platforms {
		if latest.Version != plan.Version || latest.Platforms[host] != one {
			return fmt.Errorf("published, but installed apps are not offered %s on %s yet; run the same command again to check", plan.Version, host)
		}
	}
	return nil
}

// followGitHub lets a download go where GitHub keeps its files, and nowhere else.
func followGitHub(request *http.Request, via []*http.Request) error {
	from, to := via[0].URL.Hostname(), request.URL.Hostname()
	if from == "github.com" && request.URL.Scheme == "https" && len(via) < 5 && (to == from || strings.HasSuffix(to, ".githubusercontent.com")) {
		return nil
	}
	return errors.New("unexpected redirect")
}

// runGH runs GitHub's own tool with the sign-in this machine has. A CI job sets GH_TOKEN.
func runGH(args ...string) ([]byte, error) {
	command := exec.Command("gh", args...)
	var problem bytes.Buffer
	command.Stderr = &problem
	out, err := command.Output()
	if err != nil {
		return nil, fmt.Errorf("gh %s: %w: %s", strings.Join(args[:min(2, len(args))], " "), err, strings.TrimSpace(problem.String()))
	}
	return out, nil
}

func copyFile(from, to string) error {
	in, err := os.Open(from)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.OpenFile(to, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	_, err = io.Copy(out, in)
	return errors.Join(err, out.Close())
}

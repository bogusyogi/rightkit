package release

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"rightkit/internal/door"
	"rightkit/internal/generate"
	"rightkit/internal/policy"
	"rightkit/internal/spec"
)

type Options struct {
	Root    string
	Commit  string
	Publish bool // false: package and verify only
	OneShot bool
	Gate    string
	GH      string // the gh program; "gh" on the PATH when empty
	Out     io.Writer
	Err     io.Writer
	Now     func() time.Time
}

// Package is one workspace's package as the gate stored it, verified.
type Package struct {
	Workspace string   `json:"workspace"`
	Dir       string   `json:"dir"`        // in the gate's store
	LocatedBy string   `json:"located_by"` // how its place in the store was learned
	Manifest  Manifest `json:"manifest"`
}

// Record is release.json, written beside the published files, last. Everything volatile about a release (commit,
// time, jobs, the CI run) is here and nowhere the gate keys: it is provenance, not content.
type Record struct {
	Schema      string           `json:"schema"` // rightkit.release/1
	App         string           `json:"app"`
	Version     string           `json:"version"`
	System      string           `json:"system"`
	Commit      string           `json:"commit"`
	Tree        string           `json:"tree"`
	PublishedAt string           `json:"published_at"`
	Gate        []map[string]any `json:"gate_jobs,omitempty"`
	CI          string           `json:"ci_run,omitempty"`
	Packages    []Manifest       `json:"packages"`
}

type Report struct {
	Commit   string    `json:"commit"`
	Version  string    `json:"version,omitempty"`
	Status   string    `json:"status"` // packaged, published, already-published, refused
	Reason   string    `json:"reason,omitempty"`
	Packages []Package `json:"packages,omitempty"`
	Where    string    `json:"where,omitempty"`
}

func (o *Options) gh() string {
	if o.GH != "" {
		return o.GH
	}
	return "gh"
}

func git(root string, args ...string) (string, error) {
	out, err := exec.Command("git", append([]string{"-C", root}, args...)...).Output()
	return strings.TrimSpace(string(out)), err
}

var slugRe = regexp.MustCompile(`github\.com[:/]+([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?/?$`)
var sha40Re = regexp.MustCompile(`^[0-9a-f]{40}$`)

// ciQualified says whether the repository's CI has finished and passed for that exact commit, from GitHub's own
// record of workflow_dispatch runs on the declared workflow and ref. Runs are matched strictly on the canonical
// generated run-name prefix (`Gate <40-hex-sha> (request `), exact headSha, and attempt == 1 (K18 / GC-T25:
// re-runs started on GitHub outside the gate are refused).
func (o *Options) ciQualified(slug, workflow, ref, sha string) (url string, why string) {
	if !sha40Re.MatchString(sha) {
		return "", fmt.Sprintf("commit %q is not a 40-hex SHA", sha)
	}
	out, err := exec.Command(o.gh(), "run", "list", "--repo", slug, "--workflow", workflow, "--event", "workflow_dispatch",
		"--branch", ref, "--limit", "100", "--json", "displayTitle,status,conclusion,url,attempt,headSha").Output()
	if err != nil {
		return "", fmt.Sprintf("GitHub could not be asked about %s's runs (gh): %v", workflow, err)
	}
	var runs []struct {
		DisplayTitle string
		Status       string
		Conclusion   string
		URL          string
		Attempt      int
		HeadSha      string
	}
	if err := json.Unmarshal(out, &runs); err != nil {
		return "", "gh's answer about the workflow's runs could not be read"
	}
	wantPrefix := "Gate " + sha + " (request "
	started, failed, rerun := 0, 0, 0
	for _, run := range runs {
		if !strings.HasPrefix(run.DisplayTitle, wantPrefix) {
			continue
		}
		if run.HeadSha != sha {
			continue
		}
		if run.Attempt != 1 {
			rerun++
			continue
		}
		switch {
		case run.Status == "completed" && run.Conclusion == "success":
			return run.URL, ""
		case run.Status == "completed":
			failed++
		default:
			started++
		}
	}
	switch {
	case started > 0:
		return "", "CI for this commit was started and has not finished. A started run is not a result: release when it has passed"
	case rerun > 0:
		return "", "CI for this commit was re-run outside the gate (attempt != 1, GC-T25): start a fresh gate CI run"
	case failed > 0:
		return "", "CI for this commit ran and did not pass"
	}
	return "", "CI has not run for this commit: `rightkit ci` runs the local stages and starts it"
}

func refuse(rep Report, format string, args ...any) (Report, int) {
	rep.Status, rep.Reason = "refused", fmt.Sprintf(format, args...)
	return rep, door.ExitFailed
}

// verify holds a stored package to two authoritative records: the manifest the package step wrote, and the
// SHA-256 digests returned directly by the gate in its reply (rustright fbd696b0 E2). Every file is read and
// hashed now. Nothing else is trusted: not a path, not a size, not a jobs/ record, not a self-reported file.
func verify(out door.Output) (Manifest, error) {
	var man Manifest
	if len(out.Sha256) == 0 {
		return man, fmt.Errorf("the gate's answer carries no authoritative SHA-256 digests for the stored package")
	}
	dist := filepath.Join(out.Dir, generate.DistFolder)
	raw, err := os.ReadFile(filepath.Join(dist, ManifestFile))
	if err != nil {
		return man, fmt.Errorf("no manifest in the gate's store: %v", err)
	}
	if err := json.Unmarshal(raw, &man); err != nil {
		return man, fmt.Errorf("the stored manifest cannot be read: %v", err)
	}
	gateSays := func(name string) string {
		return out.Sha256[generate.DistFolder+"/"+name]
	}
	onDisk, err := os.ReadDir(dist)
	if err != nil {
		return man, err
	}
	if len(onDisk) != len(man.Files)+1 {
		return man, fmt.Errorf("the stored package holds %d files and its manifest names %d", len(onDisk)-1, len(man.Files))
	}
	manSum, _, err := Sha256File(filepath.Join(dist, ManifestFile))
	if err != nil || gateSays(ManifestFile) == "" || manSum != gateSays(ManifestFile) {
		return man, fmt.Errorf("the stored manifest is not the one the gate recorded")
	}
	expected := map[string]bool{generate.DistFolder + "/" + ManifestFile: true}
	for _, f := range man.Files {
		expected[generate.DistFolder+"/"+f.Name] = true
		sum, size, err := Sha256File(filepath.Join(dist, f.Name))
		want := gateSays(f.Name)
		if err != nil || want == "" || sum != f.Sha256 || size != f.Size || sum != want {
			return man, fmt.Errorf("%s in the gate's store is not the file that was packaged (sha256 %s; manifest %s; gate %s)", f.Name, sum, f.Sha256, want)
		}
	}
	for rel := range out.Sha256 {
		if strings.HasPrefix(rel, generate.DistFolder+"/") && !expected[rel] {
			return man, fmt.Errorf("the gate recorded %s in %s, which is not named by the manifest", rel, generate.DistFolder)
		}
	}
	return man, nil
}

// Run packages a commit through the gate, verifies what the gate stored, and, when asked, publishes exactly that.
//
// The order is: everything that needs no compile first (the version, the destination, whether the version is
// already published, whether CI has passed for a public repository), then one gate run to the package stage, then
// verification, then the upload, then a read-back of every uploaded file. The record that says a version is
// published is written last, and only after the read-back.
func Run(o Options, pol policy.Policy) (Report, int) {
	rep := Report{}
	if o.Now == nil {
		o.Now = time.Now
	}
	sha, err := door.Head(o.Root, o.Commit)
	if err != nil {
		return refuse(rep, "%v", err)
	}
	// Load rightkit.json from the exact requested commit, never from potentially modified working-tree files.
	s, err := spec.LoadCommit(o.Root, sha)
	if err != nil {
		return refuse(rep, "%v", err)
	}
	rep.Commit = sha
	tree, _ := git(o.Root, "rev-parse", sha+"^{tree}")
	system := System()
	var packaged []string
	for _, w := range s.Workspaces {
		if w.Package != nil && len(w.Package.Artifacts[system]) > 0 {
			packaged = append(packaged, w.ID)
		}
	}
	if len(packaged) == 0 {
		return refuse(rep, "no workspace of rightkit.json packages anything for %s", system)
	}
	var dest destination
	ciRun := ""
	if o.Publish {
		if s.Release == nil {
			return refuse(rep, "rightkit.json has no 'release': there is nowhere to publish to")
		}
		// The commit's own files, not the working folder's: what is released is the commit.
		fromCommit := func(rel string) ([]byte, error) {
			out, err := exec.Command("git", "-C", o.Root, "show", sha+":"+rel).Output()
			return out, err
		}
		if rep.Version, err = VersionAt(o.Root, s.Release.Version, fromCommit); err != nil {
			return refuse(rep, "%v", err)
		}
		origin, _ := git(o.Root, "remote", "get-url", "origin")
		slug := ""
		if m := slugRe.FindStringSubmatch(origin); m != nil {
			slug = m[1]
		}
		if dest, err = newDestination(o, s, slug, rep.Version, system, sha); err != nil {
			return refuse(rep, "%v", err)
		}
		rep.Where = dest.where()
		if prior, found, err := dest.published(); err != nil {
			return refuse(rep, "%v", err)
		} else if found && prior.Commit != sha {
			return refuse(rep, "%s %s for %s is already published, from commit %s: a version is published once. Raise the version", s.App, rep.Version, system, prior.Commit)
		}
		if wf, ref, _, on := generate.CIFor(s, pol); on {
			if slug == "" {
				return refuse(rep, "a public repository's release needs its CI result, and 'origin' is not a GitHub repository")
			}
			var why string
			if ciRun, why = o.ciQualified(slug, wf, ref, sha); why != "" {
				return refuse(rep, "%s", why)
			}
		}
	}
	res, code := door.Run(door.Options{Root: o.Root, Commit: sha, To: "package", OneShot: o.OneShot, Gate: o.Gate, Err: o.Err})
	door.Print(o.Out, res)
	if code != door.ExitOK || res.Local != "pass" {
		rep.Status, rep.Reason = "refused", "the gate did not pass this commit to the package stage: "+res.Reason
		return rep, door.ExitFailed
	}
	located := map[string]door.Output{}
	for _, out := range res.Outputs {
		if out.Class == "package" || strings.HasPrefix(out.Step, "package:") {
			if _, err := os.Stat(filepath.Join(out.Dir, generate.DistFolder)); err == nil {
				located[out.Workspace] = out
			}
		}
	}
	for _, ws := range packaged {
		out, by := located[ws], "the gate's answer to this request"
		if out.Dir == "" || len(out.Sha256) == 0 {
			return refuse(rep, "the gate answered workspace %s without an authoritative stored package folder and SHA-256 digests; historical jobs/ guessing is forbidden (requires rustright fbd696b0 RR-1)", ws)
		}
		man, err := verify(out)
		if err != nil {
			return refuse(rep, "workspace %s: %v. Nothing was published", ws, err)
		}
		if man.App != s.App || man.Workspace != ws || man.System != system || (o.Publish && man.Version != rep.Version) {
			return refuse(rep, "workspace %s: the stored package is %s %s for %s, not %s %s for %s", ws, man.App, man.Version, man.System, s.App, rep.Version, system)
		}
		rep.Packages = append(rep.Packages, Package{Workspace: ws, Dir: out.Dir, LocatedBy: by, Manifest: man})
	}
	if !o.Publish {
		rep.Status = "packaged"
		return rep, door.ExitOK
	}
	record := Record{Schema: "rightkit.release/1", App: s.App, Version: rep.Version, System: system, Commit: sha, Tree: tree,
		PublishedAt: o.Now().UTC().Format(time.RFC3339), CI: ciRun, Packages: []Manifest{}}
	for _, job := range res.Jobs {
		record.Gate = append(record.Gate, map[string]any{"job": job["job"], "workspace": job["workspace"], "gate_commit": job["gate_commit"]})
	}
	for _, p := range rep.Packages {
		record.Packages = append(record.Packages, p.Manifest)
	}
	if prior, found, _ := dest.published(); found {
		if samePackages(prior.Packages, record.Packages) {
			rep.Status = "already-published"
			return rep, door.ExitOK
		}
		return refuse(rep, "%s %s for %s is already published from this commit with other bytes: the published files are not replaced. Raise the version", s.App, rep.Version, system)
	}
	for _, p := range rep.Packages {
		for _, f := range p.Manifest.Files {
			src := filepath.Join(p.Dir, generate.DistFolder, f.Name)
			if err := dest.put(src, f.Name); err != nil {
				return refuse(rep, "uploading %s: %v. The release is not recorded as published", f.Name, err)
			}
			// What arrived is read back and hashed: the published file is the qualified file, or nothing is recorded.
			if sum, err := dest.sha256(f.Name); err != nil || sum != f.Sha256 {
				return refuse(rep, "%s at the destination is not the file that was packaged (sha256 %s, want %s; %v). The release is not recorded as published", f.Name, sum, f.Sha256, err)
			}
		}
	}
	raw, _ := json.MarshalIndent(record, "", "  ")
	if err := dest.record(append(raw, '\n')); err != nil {
		return refuse(rep, "the files are uploaded and verified, and the release record could not be written: %v", err)
	}
	rep.Status = "published"
	return rep, door.ExitOK
}

func samePackages(a, b []Manifest) bool {
	x, _ := json.Marshal(a)
	y, _ := json.Marshal(b)
	return bytes.Equal(x, y)
}

// A destination is where released files go. It can put a file, hash what it holds, and keep the release record.
type destination interface {
	where() string
	published() (Record, bool, error)
	put(src, name string) error
	sha256(name string) (string, error)
	record(raw []byte) error
}

const recordFile = "release.json"

func newDestination(o Options, s *spec.Spec, slug, version, system, sha string) (destination, error) {
	switch s.Release.Publish.Kind {
	case "dir":
		root := os.Getenv(s.Release.Publish.RootEnv)
		if info, err := os.Stat(root); root == "" || err != nil || !info.IsDir() {
			return nil, fmt.Errorf("the release folder is named by %s, which is not set to a folder on this machine", s.Release.Publish.RootEnv)
		}
		return dirDest{filepath.Join(root, s.App, version, system)}, nil
	case "gh-release":
		if slug == "" {
			return nil, fmt.Errorf("a GitHub release needs 'origin' to be a GitHub repository")
		}
		return ghDest{gh: o.gh(), slug: slug, tag: "v" + version, system: system, sha: sha}, nil
	}
	return nil, fmt.Errorf("unknown destination %q", s.Release.Publish.Kind)
}

type dirDest struct{ dir string }

func (d dirDest) where() string { return d.dir }
func (d dirDest) published() (Record, bool, error) {
	var r Record
	raw, err := os.ReadFile(filepath.Join(d.dir, recordFile))
	if os.IsNotExist(err) {
		return r, false, nil
	} else if err != nil {
		return r, false, err
	}
	return r, true, json.Unmarshal(raw, &r)
}
func (d dirDest) put(src, name string) error { return copyFile(src, filepath.Join(d.dir, name)) }
func (d dirDest) sha256(name string) (string, error) {
	sum, _, err := Sha256File(filepath.Join(d.dir, name))
	return sum, err
}
func (d dirDest) record(raw []byte) error {
	tmp := filepath.Join(d.dir, recordFile+".tmp")
	if err := os.WriteFile(tmp, raw, 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, filepath.Join(d.dir, recordFile))
}

// ghDest is a GitHub release of the repository, tagged v<version> at the released commit. Each system's files and
// record carry the system in the record's name, so the Dell and the Mac each publish their own.
type ghDest struct{ gh, slug, tag, system, sha string }

func (d ghDest) run(args ...string) ([]byte, error) {
	out, err := exec.Command(d.gh, args...).Output()
	if exit, ok := err.(*exec.ExitError); ok {
		err = fmt.Errorf("gh %s: %s", strings.Join(args, " "), strings.TrimSpace(string(exit.Stderr)))
	}
	return out, err
}
func (d ghDest) recordName() string { return "release-" + d.system + ".json" }
func (d ghDest) where() string      { return "github.com/" + d.slug + " release " + d.tag }
func (d ghDest) download(name string) ([]byte, error) {
	tmp, err := os.MkdirTemp("", "rightkit-release-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(tmp)
	if _, err := d.run("release", "download", d.tag, "--repo", d.slug, "--pattern", name, "--dir", tmp); err != nil {
		return nil, err
	}
	return os.ReadFile(filepath.Join(tmp, name))
}
func (d ghDest) published() (Record, bool, error) {
	var r Record
	if _, err := d.run("release", "view", d.tag, "--repo", d.slug, "--json", "tagName"); err != nil {
		return r, false, nil // no release of that tag yet
	}
	raw, err := d.download(d.recordName())
	if err != nil {
		return r, false, nil // a release without this system's record: this system is not published
	}
	return r, true, json.Unmarshal(raw, &r)
}
func (d ghDest) put(src, name string) error {
	if _, err := d.run("release", "view", d.tag, "--repo", d.slug, "--json", "tagName"); err != nil {
		if _, err := d.run("release", "create", d.tag, "--repo", d.slug, "--target", d.sha, "--title", d.tag, "--notes", "Released by rightkit from "+d.sha); err != nil {
			return err
		}
	}
	_, err := d.run("release", "upload", d.tag, src, "--repo", d.slug)
	return err
}
func (d ghDest) sha256(name string) (string, error) {
	raw, err := d.download(name)
	if err != nil {
		return "", err
	}
	tmp, err := os.CreateTemp("", "rightkit-verify-")
	if err != nil {
		return "", err
	}
	defer os.Remove(tmp.Name())
	if _, err := tmp.Write(raw); err != nil {
		return "", err
	}
	tmp.Close()
	sum, _, err := Sha256File(tmp.Name())
	return sum, err
}
func (d ghDest) record(raw []byte) error {
	tmp, err := os.MkdirTemp("", "rightkit-record-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(tmp)
	path := filepath.Join(tmp, d.recordName())
	if err := os.WriteFile(path, raw, 0o644); err != nil {
		return err
	}
	_, err = d.run("release", "upload", d.tag, path, "--repo", d.slug)
	return err
}

package registry

import (
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"sync"
	"time"
)

const cratesToken = "cargo-registry:https://github.com/rust-lang/crates.io-index"

// crates.io takes about one new version a minute, so a long list waits many times.
const rateLimitWaits = 30

type Crate struct {
	Name     string
	Version  string
	manifest string
	needs    []string
	dev      []string
}

var crateName = regexp.MustCompile(`^rightkit-[a-z0-9-]+$`)

// Crates publishes the named crates, the ones others need first. Every check of every crate comes before the first upload.
// With resume, a version that is already live is left alone; without it, that is an error.
func (p *Publisher) Crates(names []string, resume bool) error {
	for _, name := range names {
		if !crateName.MatchString(name) {
			return fmt.Errorf("%q is not a RightKit crate", name)
		}
	}
	if err := p.resolve(); err != nil {
		return err
	}
	if err := p.advisoriesReviewed(time.Now()); err != nil {
		return err
	}
	cargo, env, err := p.cargo()
	if err != nil {
		return err
	}
	work, err := scratch()
	if err != nil {
		return err
	}
	defer os.RemoveAll(work)
	// The workspace's own files come too: a crate that inherits from the workspace cannot be packaged without them.
	if err := p.unpack(work, "Cargo.toml", "Cargo.lock", "crates", "vendor"); err != nil {
		return err
	}
	out, err := p.Run(Command{Name: cargo, Args: []string{"metadata", "--no-deps", "--offline", "--format-version", "1", "--manifest-path", filepath.Join(work, "Cargo.toml")}, Dir: work, Env: env, Limit: 2 * time.Minute})
	if err != nil {
		return fmt.Errorf("cargo metadata: %w", err)
	}
	crates, err := inOrder([]byte(out), names)
	if err != nil {
		return err
	}
	if err := p.assetsKnown(crates); err != nil {
		return err
	}
	var todo []Crate
	for _, c := range crates {
		sum, err := p.checksum(c)
		if err != nil {
			return err
		}
		if sum != "" {
			if !resume {
				return fmt.Errorf("%s %s is already on crates.io: bump the version, or give --resume to leave it alone", c.Name, c.Version)
			}
			p.Log(fmt.Sprintf("%s %s is already live", c.Name, c.Version))
			continue
		}
		dir := filepath.Dir(c.manifest)
		folder, err := inside(work, dir)
		if err != nil {
			return err
		}
		if err := p.notRed(c.Name, folder); err != nil {
			return err
		}
		if err := p.noSecrets(dir, folder); err != nil {
			return err
		}
		todo = append(todo, c)
	}
	start := time.Now()
	if err := p.admitCrates(todo); err != nil {
		return err
	}
	p.Log(fmt.Sprintf("Gate verified %d builds in %s", len(todo), time.Since(start).Round(time.Millisecond)))
	if p.CheckOnly {
		for _, c := range todo {
			p.Log(fmt.Sprintf("%s %s can be published", c.Name, c.Version))
		}
		return nil
	}
	if len(todo) == 0 {
		return nil
	}
	prepareEnv := env
	if runtime.GOOS == "darwin" {
		token, err := p.Token(cratesToken)
		if err != nil {
			return err
		}
		env = append(slices.Clone(env), "CARGO_REGISTRY_TOKEN="+token, "CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS=cargo:token")
	}
	target := filepath.Join(work, "package-target")
	for sent := 0; sent < len(todo); {
		group := nextPackages(todo[sent:])
		sums, err := p.preparePackages(cargo, prepareEnv, target, group)
		if err != nil {
			return fmt.Errorf("%w (%d of %d published; run it again with --resume)", err, sent, len(todo))
		}
		n, err := p.publishPackages(cargo, env, target, group, sums)
		sent += n
		if err != nil {
			return fmt.Errorf("%w (%d of %d published; run it again with --resume)", err, sent, len(todo))
		}
	}
	return nil
}

const maxParallelPublishes = 3

// A rate limit applies to the account. Share the longest deadline, without
// adding simultaneous waits together. Only the first caller sleeps.
type registryPause struct {
	mu    sync.Mutex
	ready chan struct{}
	until time.Time
}

func (r *registryPause) wait() {
	r.mu.Lock()
	ready := r.ready
	r.mu.Unlock()
	if ready != nil {
		<-ready
	}
}

func (r *registryPause) pause(delay time.Duration, sleep func(time.Duration)) {
	r.mu.Lock()
	deadline := time.Now().Add(delay)
	if r.ready != nil {
		if deadline.After(r.until) {
			r.until = deadline
		}
		ready := r.ready
		r.mu.Unlock()
		<-ready
		return
	}
	r.ready, r.until = make(chan struct{}), deadline
	for {
		r.mu.Unlock()
		sleep(delay)
		r.mu.Lock()
		if !r.until.After(deadline) {
			break
		}
		delay, deadline = r.until.Sub(deadline), r.until
	}
	close(r.ready)
	r.ready = nil
	r.mu.Unlock()
}

// nextPackages has already excluded dependencies within this group. Wait for
// all in-flight registry checks before starting dependents or reporting resume.
func (p *Publisher) publishPackages(cargo string, env []string, target string, group []Crate, sums map[string]string) (int, error) {
	var mu, logMu sync.Mutex
	var pause registryPause
	var first error
	var workers sync.WaitGroup
	next, sent := 0, 0
	worker := *p
	worker.Log = func(line string) { logMu.Lock(); defer logMu.Unlock(); p.Log(line) }
	for i := range min(maxParallelPublishes, len(group)) {
		workers.Add(1)
		go func() {
			defer workers.Done()
			dir := filepath.Join(target, fmt.Sprintf("upload-%d", i))
			for {
				pause.wait()
				mu.Lock()
				if first != nil || next == len(group) {
					mu.Unlock()
					return
				}
				c := group[next]
				next++
				mu.Unlock()
				err := worker.uploadWithPause(cargo, env, dir, c, sums[c.Name], &pause)
				mu.Lock()
				if err == nil {
					sent++
				} else if first == nil {
					first = err
				}
				mu.Unlock()
			}
		}()
	}
	workers.Wait()
	return sent, first
}

func (p *Publisher) uploadCrate(cargo string, env []string, target string, c Crate, want string) error {
	return p.uploadWithPause(cargo, env, target, c, want, &registryPause{})
}

func (p *Publisher) uploadWithPause(cargo string, env []string, target string, c Crate, want string, pause *registryPause) error {
	args := []string{"publish", "--no-verify", "--locked", "--manifest-path", c.manifest, "--target-dir", target}
	folder := filepath.Dir(c.manifest)
	var failed error
	for tries := 0; ; tries++ {
		pause.wait()
		start := time.Now()
		_, failed = p.Run(Command{Name: cargo, Args: args, Dir: folder, Env: env, Limit: 10 * time.Minute})
		p.Log(fmt.Sprintf("%s publish attempt %d took %s", c.Name, tries+1, time.Since(start).Round(time.Millisecond)))
		if failed == nil || tries == rateLimitWaits {
			break
		}
		wait, limited := rateLimit(failed.Error(), time.Now())
		if !limited {
			break
		}
		p.Log(fmt.Sprintf("crates.io takes no more for now: %s goes up in %s", c.Name, wait.Round(time.Second)))
		pause.pause(wait, p.Sleep)
	}
	// An upload whose answer was lost is still an upload, so the index decides, not cargo's exit.
	start := time.Now()
	defer func() {
		p.Log(fmt.Sprintf("%s registry verification took %s", c.Name, time.Since(start).Round(time.Millisecond)))
	}()
	tries := 20
	if failed != nil {
		tries = 2
	}
	for try := 1; ; try++ {
		got, err := p.checksum(c)
		if err != nil {
			return err
		}
		if got == want {
			p.Log(fmt.Sprintf("%s %s published, sha256 %s", c.Name, c.Version, want))
			return nil
		}
		if got != "" {
			return fmt.Errorf("crates.io holds %s %s with sha256 %s, not the packaged %s", c.Name, c.Version, got, want)
		}
		if try == tries {
			break
		}
		p.Sleep(15 * time.Second)
	}
	if failed != nil {
		return fmt.Errorf("publishing %s %s: %w", c.Name, c.Version, failed)
	}
	return fmt.Errorf("%s %s was uploaded, but crates.io does not list it after 5 minutes", c.Name, c.Version)
}

var tryAgain = regexp.MustCompile(`(?i)try again after ([^.]+?GMT)`)

// rateLimit reads crates.io's refusal: nothing was published, and it names the time to ask again.
func rateLimit(text string, now time.Time) (time.Duration, bool) {
	if !strings.Contains(text, "429") || !strings.Contains(strings.ToLower(text), "too many") {
		return 0, false
	}
	if found := tryAgain.FindStringSubmatch(text); found != nil {
		if at, err := http.ParseTime(found[1]); err == nil {
			return min(max(at.Sub(now), 0)+5*time.Second, 15*time.Minute), true
		}
	}
	return time.Minute, true
}

// checksum is what crates.io lists for this version, or nothing when it is not there.
func (p *Publisher) checksum(c Crate) (string, error) {
	address := p.Index + "/" + indexPath(c.Name)
	for tries := 0; ; tries++ {
		status, body, err := get(address, "")
		if err != nil {
			return "", err
		}
		if status == http.StatusTooManyRequests && tries < 4 {
			p.Sleep(time.Minute)
			continue
		}
		if status == http.StatusNotFound {
			return "", nil
		}
		if status != http.StatusOK {
			return "", fmt.Errorf("the crates.io index answered %d for %s", status, c.Name)
		}
		for line := range strings.Lines(string(body)) {
			var entry struct{ Vers, Cksum string }
			if strings.TrimSpace(line) == "" {
				continue
			}
			if err := json.Unmarshal([]byte(line), &entry); err != nil {
				return "", fmt.Errorf("the crates.io index of %s: %w", c.Name, err)
			}
			if entry.Vers != c.Version {
				continue
			}
			if entry.Cksum == "" {
				return "", fmt.Errorf("the crates.io index gives no checksum for %s %s", c.Name, c.Version)
			}
			return entry.Cksum, nil
		}
		return "", nil
	}
}

// indexPath is where the index keeps a name of four letters or more, which every RightKit name is.
func indexPath(name string) string { return name[:2] + "/" + name[2:4] + "/" + name }

func inOrder(metadata []byte, names []string) ([]Crate, error) {
	var listed struct {
		Packages []struct {
			Name, Version string
			Manifest      string `json:"manifest_path"`
			Dependencies  []struct{ Name, Kind string }
		}
	}
	if err := json.Unmarshal(metadata, &listed); err != nil {
		return nil, fmt.Errorf("cargo metadata: %w", err)
	}
	found := map[string]Crate{}
	for _, pkg := range listed.Packages {
		c := Crate{Name: pkg.Name, Version: pkg.Version, manifest: pkg.Manifest}
		for _, d := range pkg.Dependencies {
			// A dev-dependency may point back at the crate that needs this one, and publishing does not wait for it.
			if d.Kind == "dev" {
				c.dev = append(c.dev, d.Name)
			} else {
				c.needs = append(c.needs, d.Name)
			}
		}
		found[pkg.Name] = c
	}
	var order []Crate
	state := map[string]int{}
	var visit func(string) error
	visit = func(name string) error {
		switch state[name] {
		case 1:
			return fmt.Errorf("%s needs itself", name)
		case 2:
			return nil
		}
		c, ok := found[name]
		if !ok {
			return fmt.Errorf("the commit has no crate %s", name)
		}
		state[name] = 1
		for _, need := range c.needs {
			if slices.Contains(names, need) {
				if err := visit(need); err != nil {
					return err
				}
			}
		}
		state[name] = 2
		order = append(order, c)
		return nil
	}
	for _, name := range names {
		if err := visit(name); err != nil {
			return nil, err
		}
	}
	return order, nil
}

// cargo finds the real program: a script of that name on the PATH is a guard that refuses to run it.
func (p *Publisher) cargo() (string, []string, error) {
	env := os.Environ()
	if p.Cargo != "" {
		return p.Cargo, env, nil
	}
	name := "cargo"
	if runtime.GOOS == "windows" {
		name = "cargo.exe"
	}
	path := os.Getenv("PATH")
	for _, folder := range filepath.SplitList(path) {
		file := filepath.Join(folder, name)
		if program(file) {
			p.Cargo = file
			return file, append(env, "PATH="+folder+string(os.PathListSeparator)+path), nil
		}
	}
	return "", nil, fmt.Errorf("no %s program on the PATH", name)
}

func program(file string) bool {
	f, err := os.Open(file)
	if err != nil {
		return false
	}
	defer f.Close()
	head := make([]byte, 2)
	n, _ := f.Read(head)
	return n == 2 && string(head) != "#!"
}

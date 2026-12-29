package owner

import (
	"errors"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
)

// Environment names of the owner-door launch (owner_launch.rs, control.rs).
const (
	EnvHidden      = "RIGHTKIT_QA_HIDDEN"
	EnvMute        = "RIGHTKIT_QA_MUTE"
	EnvWindowLabel = "RIGHTKIT_QA_WINDOW_LABEL"
	// EnvAuthFile names the user-only file that holds the run token (token::ENV_AUTH_FILE).
	EnvAuthFile = "RIGHTKIT_QA_CONTROL_TOKEN_FILE"
	// EnvOwnerKey is the retired Linux owner key; a launched app never receives it.
	EnvOwnerKey = "RIGHTKIT_OWNER_KEY"

	tokenFileName = "owner-control.token"
)

// removedSwitches are variables a Windows launch removes from the app's environment.
var removedSwitches = []string{
	"RIGHTKIT_SUITE_ROOT",
	"RIGHTKIT_CONTROL_SERVICE",
	"RIGHTKIT_QA_FOCUS",
	"RIGHTKIT_QA_BACKGROUND",
	"RIGHTKIT_QA_NATIVE",
}

// reservedEnv are names the launch sets or removes itself; a caller's environment may not carry
// them.
var reservedEnv = []string{
	EnvAuthFile,
	EnvOwnerKey,
	EnvHidden,
	EnvMute,
	EnvWindowLabel,
	"RIGHTKIT_SUITE_ROOT",
	"RIGHTKIT_CONTROL_SERVICE",
	"RIGHTKIT_QA_FOCUS",
	"RIGHTKIT_QA_BACKGROUND",
	"RIGHTKIT_QA_NATIVE",
}

var credentialWords = []string{"TOKEN", "SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "PRIVATE_KEY", "CREDENTIAL"}

// EnvPair is one environment entry of the launched app.
type EnvPair struct{ Key, Value string }

// OwnerLaunch says how to start an installed app through its owner door.
type OwnerLaunch struct {
	App         string
	Binary      string
	ProductDirs []string
	RunDir      string
	Hidden      bool
	Mute        bool
	Focus       bool
	// WindowLabel is the label of the window to drive ("" = none; Rust's None).
	WindowLabel     string
	HelperProcesses []string
	StartupTimeout  time.Duration
	Ready           Locator
	Env             []EnvPair
	EnvKeys         []string
	TokenFile       string // "" = the launch mints a token into RunDir
	FreshStart      bool
	// The rest keep the defaults when "" / nil / false / 0.
	// HomeDir overrides the private Linux home, WorkDir the Linux working directory (RunDir).
	HomeDir string
	WorkDir string
	// RemoveEnv names variables of the runner that a directly started app does not inherit.
	RemoveEnv []string
	// OwnSessionVariable, when set, starts a Linux app under SharedXSession(OwnSessionVariable).
	OwnSessionVariable string
	// DieWithRunner kills the app when the runner dies, on Linux and Windows. On Windows the app
	// and everything it starts share one job, which also ends when the app is stopped. macOS
	// ignores it: `open` starts the app, so it is not the runner's child and outlives a crashed
	// runner.
	DieWithRunner bool
	// QuitGrace is how long a macOS app started through `open` may take to quit on SIGTERM
	// before its tree is ended (0 = none).
	QuitGrace time.Duration
}

// NewOwnerLaunch is OwnerLaunch::new: hidden, muted, not focused, ready on `body *`, 60 s startup.
func NewOwnerLaunch(app, binary, runDir string) OwnerLaunch {
	return OwnerLaunch{
		App:            app,
		Binary:         binary,
		RunDir:         runDir,
		Hidden:         true,
		Mute:           true,
		StartupTimeout: 60 * time.Second,
		Ready:          Css("body *"),
	}
}

// WithHidden is OwnerLaunch::hidden.
func (s OwnerLaunch) WithHidden(v bool) OwnerLaunch { s.Hidden = v; return s }

// WithMute is OwnerLaunch::mute.
func (s OwnerLaunch) WithMute(v bool) OwnerLaunch { s.Mute = v; return s }

// WithFocus is OwnerLaunch::focus.
func (s OwnerLaunch) WithFocus(v bool) OwnerLaunch { s.Focus = v; return s }

// WithHelpers is OwnerLaunch::helpers: helper process names that must be gone after quit.
func (s OwnerLaunch) WithHelpers(names ...string) OwnerLaunch {
	s.HelperProcesses = append([]string(nil), names...)
	return s
}

// WithReady is OwnerLaunch::ready: the element whose presence says the window is ready.
func (s OwnerLaunch) WithReady(l Locator) OwnerLaunch { s.Ready = l; return s }

// WithEnv is OwnerLaunch::env.
func (s OwnerLaunch) WithEnv(env []EnvPair, declaredKeys []string) OwnerLaunch {
	s.Env = env
	s.EnvKeys = declaredKeys
	return s
}

// WithTokenFile is OwnerLaunch::token_file.
func (s OwnerLaunch) WithTokenFile(path string) OwnerLaunch { s.TokenFile = path; return s }

// WithFreshStart is OwnerLaunch::fresh_start.
func (s OwnerLaunch) WithFreshStart(v bool) OwnerLaunch { s.FreshStart = v; return s }

// LinuxHome is OwnerLaunch::linux_home: the private home of a Linux run, beside the run directory.
func (s OwnerLaunch) LinuxHome() string {
	if s.HomeDir != "" {
		return s.HomeDir
	}
	parent := filepath.Dir(s.RunDir)
	if parent == s.RunDir || parent == "." {
		return filepath.Join(s.RunDir, "home")
	}
	return filepath.Join(parent, "rkqa-linux-home")
}

func (s OwnerLaunch) processNames() []string {
	names := append([]string(nil), s.HelperProcesses...)
	if own := filepath.Base(s.Binary); own != "" && own != "." {
		names = append(names, own)
	}
	return names
}

// KeyNamesCredential is control::key_names_credential.
func KeyNamesCredential(key string) bool {
	up := strings.ToUpper(key)
	for _, w := range credentialWords {
		if strings.Contains(up, w) {
			return true
		}
	}
	return false
}

// EnvKeyAllowed is control::env_key_allowed: a key naming a credential is refused (except the
// token-file variable, whose value is a path); with macosRules a key must start with RIGHTKIT_
// or be declared.
func EnvKeyAllowed(key string, declared []string, macosRules bool) error {
	if key == EnvAuthFile {
		return nil
	}
	if KeyNamesCredential(key) {
		return errf("environment key %s names a credential; secrets are never passed to a launched app through its command line or environment", key)
	}
	if macosRules && !strings.HasPrefix(strings.ToUpper(key), "RIGHTKIT_") {
		for _, d := range declared {
			if d == key {
				return nil
			}
		}
		return errf("environment key %s would be exposed in `open` arguments; macOS launches carry only RIGHTKIT_* keys and the keys declared in [ui] env_keys", key)
	}
	return nil
}

func checkEnv(spec OwnerLaunch) error {
	for _, e := range spec.Env {
		for _, r := range reservedEnv {
			if e.Key == r {
				return errf("environment key %s is set by the owner-door launch itself and cannot be passed", e.Key)
			}
		}
		if err := EnvKeyAllowed(e.Key, spec.EnvKeys, runtime.GOOS == "darwin"); err != nil {
			return err
		}
		if e.Key == "" || strings.ContainsAny(e.Key, "=\x00") || strings.Contains(e.Value, "\x00") {
			return errf("environment entry %q cannot be passed to a process", e.Key)
		}
	}
	return nil
}

// buildEnv makes the app's environment from the parent's: drop removeFirst, set the entries of
// set, set the token-file variable, then drop removeAfter. Names compare without case on Windows.
func buildEnv(parent, removeFirst []string, set []EnvPair, tokenFile string, removeAfter []string) []string {
	fold := func(k string) string {
		if runtime.GOOS == "windows" {
			return strings.ToUpper(k)
		}
		return k
	}
	idx := map[string]int{}
	var out []EnvPair
	put := func(k, v string) {
		f := fold(k)
		if i, ok := idx[f]; ok {
			out[i] = EnvPair{k, v}
			return
		}
		idx[f] = len(out)
		out = append(out, EnvPair{k, v})
	}
	del := func(k string) {
		f := fold(k)
		if i, ok := idx[f]; ok {
			out[i].Key = ""
			delete(idx, f)
		}
	}
	for _, e := range parent {
		start := 0
		if strings.HasPrefix(e, "=") {
			start = 1 // Windows drive-cwd entries such as "=C:=C:\dir"
		}
		if i := strings.IndexByte(e[start:], '='); i >= 0 {
			put(e[:start+i], e[start+i+1:])
		}
	}
	for _, k := range removeFirst {
		del(k)
	}
	for _, e := range set {
		put(e.Key, e.Value)
	}
	put(EnvAuthFile, tokenFile)
	for _, k := range removeAfter {
		del(k)
	}
	res := make([]string, 0, len(out))
	for _, e := range out {
		if e.Key != "" {
			res = append(res, e.Key+"="+e.Value)
		}
	}
	return res
}

// ------------------------------------------------------------------------------- token file

func wellFormedToken(t string) bool {
	if len(t) != TokenHexLen {
		return false
	}
	for i := 0; i < len(t); i++ {
		c := t[i]
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}

// ReadTokenFile is token::read_file: the first non-empty line of an absolute path without . or
// .. components, which must be a 64-character lowercase hex token. Fails closed as the Rust
// reader does: the file is opened once without following a link and is read only if that same
// handle is a regular file owned by this account that no other principal can reach.
func ReadTokenFile(path string) (string, error) {
	bad := !filepath.IsAbs(path)
	for _, part := range strings.FieldsFunc(path, func(r rune) bool { return r == '/' || r == '\\' }) {
		if part == "." || part == ".." {
			bad = true
		}
	}
	if bad {
		return "", errf("the control token file must be an absolute path without . or .. components: %s", path)
	}
	text, err := readPrivateFile(path)
	if err != nil {
		return "", errf("the control token file %s is not usable: %v", path, err)
	}
	first := ""
	for _, line := range strings.Split(string(text), "\n") {
		if l := strings.TrimSpace(line); l != "" {
			first = l
			break
		}
	}
	if !wellFormedToken(first) {
		return "", errf("the control token file %s does not hold a %d-character lowercase hex token", path, TokenHexLen)
	}
	return first, nil
}

// ------------------------------------------------------------------------------------ guards

// FocusReport says whether the app's window ever came to the front (focus_watch.rs).
type FocusReport struct {
	FrontmostBefore               *string
	FrontmostAfter                *string
	FrontmostUnchanged            bool
	FrontmostStates               []string
	OwnedNeverFrontmost           bool
	OwnedFrontmostPids            []uint32
	FrontmostPidUnavailableSample int
	OwnedNeverFrontmostFailure    *string
}

// FocusWatch samples the foreground while a hidden app runs. The watch itself (a Windows
// foreground hook, a macOS poll) is not ported; the caller supplies one through Guards.
type FocusWatch interface {
	TrackPrimary(pid uint32)
	Report() FocusReport
	Finish() FocusReport
}

// Guards are the safety checks of a launch that belong to other parts of rightkit-qa: the
// snapshot of the owner's real data, the installed-location rule, the owner pass, the
// foreground watch. They are supplied by the caller and are not defaulted away: a launch
// against the installed app refuses to start without the ones it needs.
type Guards struct {
	// RequireArmed refuses unless a snapshot of the app's real data is armed (snapshot::require_armed).
	// Required outside Linux.
	RequireArmed func() error
	// RequireInstalled refuses a binary that is not under an installed-apps location
	// (require_installed). Required outside Linux.
	RequireInstalled func(binary string, productDirs []string) error
	// RequirePass refuses unless the owner pass for this machine, account and app exists
	// (require_pass). Required.
	RequirePass func(app string) error
	// HoldDataRoots moves the live data aside for a fresh start (hold_data_roots). Required only
	// when OwnerLaunch.FreshStart is set outside Linux.
	HoldDataRoots func() error
	// StartFocusWatch begins the foreground watch of a hidden launch; nil means no watch runs and
	// QuitReport.Focus stays nil (a hidden-launch focus check then has nothing to prove it).
	StartFocusWatch func() FocusWatch
	// RunningProcesses lists the running processes whose image name is one of names; nil uses
	// RunningProcesses (tasklist / ps).
	RunningProcesses func(names []string) ([]string, error)
}

func (g Guards) running(names []string) ([]string, error) {
	if g.RunningProcesses != nil {
		return g.RunningProcesses(names)
	}
	return RunningProcesses(names)
}

// normName is snapshot::norm_name: base name, lowercase, without ".exe".
func normName(n string) string {
	if i := strings.LastIndexAny(n, `/\`); i >= 0 {
		n = n[i+1:]
	}
	return strings.TrimSuffix(strings.ToLower(strings.TrimSpace(n)), ".exe")
}

// RunningProcesses is snapshot::running_processes: the running processes whose image name is
// one of names.
func RunningProcesses(names []string) ([]string, error) {
	want := map[string]bool{}
	for _, n := range names {
		want[normName(n)] = true
	}
	all, err := listProcessNames()
	if err != nil {
		return nil, err
	}
	var out []string
	for _, p := range all {
		if want[normName(p)] {
			out = append(out, p)
		}
	}
	return out, nil
}

// ------------------------------------------------------------------------------------ tracker

// Tracker records the processes a scenario starts so none outlives it (process::Tracker).
type Tracker struct {
	mu   sync.Mutex
	pids map[uint32]string
}

// NewTracker returns an empty tracker.
func NewTracker() *Tracker { return &Tracker{pids: map[uint32]string{}} }

// Register records a started process.
func (t *Tracker) Register(pid uint32, label string) {
	t.mu.Lock()
	t.pids[pid] = label
	t.mu.Unlock()
}

// Forget drops a process that has ended.
func (t *Tracker) Forget(pid uint32) {
	t.mu.Lock()
	delete(t.pids, pid)
	t.mu.Unlock()
}

// KillAll ends every recorded process tree.
func (t *Tracker) KillAll() {
	t.mu.Lock()
	pids := make([]uint32, 0, len(t.pids))
	for pid := range t.pids {
		pids = append(pids, pid)
	}
	t.pids = map[uint32]string{}
	t.mu.Unlock()
	for _, pid := range pids {
		killTree(pid)
	}
}

// AssertNoOrphans is nil when every recorded process has ended; a survivor is ended and named.
func (t *Tracker) AssertNoOrphans() error {
	t.mu.Lock()
	var left []string
	for pid, label := range t.pids {
		if processAlive(pid) {
			left = append(left, label+" (pid "+itoa(pid)+")")
		}
	}
	t.mu.Unlock()
	if len(left) == 0 {
		return nil
	}
	t.KillAll()
	return errf("processes leaked past the scenario: %s", strings.Join(left, ", "))
}

func itoa(pid uint32) string { return strconv.FormatUint(uint64(pid), 10) }

func probeEndpoint(endpoint string) bool { return daemon.Probe(endpoint) }

// -------------------------------------------------------------------------------- the app

// QuitReport is what a quit proved (owner_launch.rs QuitReport).
type QuitReport struct {
	PID            uint32
	ProcessGone    bool
	EndpointClosed bool
	HelpersRunning []string
	// Focus is nil when no foreground watch ran.
	Focus *FocusReport
}

// child is the started process.
type child struct {
	cmd  *exec.Cmd
	pid  uint32
	done chan struct{}
	// quitGrace is OwnerLaunch.QuitGrace.
	quitGrace time.Duration
	// release closes the Windows job of a DieWithRunner app; nil otherwise.
	release func()
}

func startChild(cmd *exec.Cmd) (*child, error) {
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	return watchChild(cmd), nil
}

// watchChild reaps a started command.
func watchChild(cmd *exec.Cmd) *child {
	c := &child{cmd: cmd, pid: uint32(cmd.Process.Pid), done: make(chan struct{})}
	go func() {
		_ = cmd.Wait()
		close(c.done)
	}()
	return c
}

// App is a running app driven through its owner door (RunningApp). The door's methods (Click,
// Wait, Tree, ...) are promoted from the embedded *OwnerApp, as Rust's Deref does.
type App struct {
	*OwnerApp
	spec       OwnerLaunch
	guards     Guards
	child      *child
	pid        uint32
	token      string
	tokenFile  string
	ownsToken  bool
	logPath    string
	tracker    *Tracker
	focus      FocusWatch
	focusFinal *FocusReport
	stopped    bool
	// Preserve the fixture identity for existing recovery records.
	fixture *IsolatedFixture
}

// RunningApp is the Rust name of App.
type RunningApp = App

type started struct {
	owner *OwnerApp
	child *child
	pid   uint32
}

func logTail(path string) string {
	b, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	return tailText(string(b), 1500)
}

// tailText is util::tail: the last max bytes of s, from a character boundary.
func tailText(s string, max int) string {
	if len(s) <= max {
		return s
	}
	start := len(s) - max
	for start < len(s) && !isRuneStart(s[start]) {
		start++
	}
	return s[start:]
}

func isRuneStart(b byte) bool { return b&0xC0 != 0x80 }

// Owner is RunningApp::owner: the door client.
func (a *App) Owner() *OwnerApp { return a.OwnerApp }

// Pid is the app's process id.
func (a *App) Pid() uint32 { return a.pid }

// TokenFile is the run's token file.
func (a *App) TokenFile() string { return a.tokenFile }

// LogPath is the app's stdout/stderr log.
func (a *App) LogPath() string { return a.logPath }

// Spec is the launch spec.
func (a *App) Spec() OwnerLaunch { return a.spec }

// Stopped reports whether Quit has run.
func (a *App) Stopped() bool { return a.stopped }

// FocusReport is RunningApp::focus_report: the live report while the watch runs, else the final one.
func (a *App) FocusReport() *FocusReport {
	if a.focus != nil {
		r := a.focus.Report()
		return &r
	}
	return a.focusFinal
}

// Quit is RunningApp::quit: end the app and report what is left: the process, its endpoint, its
// helper processes and (when a watch ran) whether the window ever came to the front. A second
// quit is an error.
func (a *App) Quit() (QuitReport, error) {
	if a.stopped {
		return QuitReport{}, errf("the app was already quit")
	}
	a.stopped = true
	endpoint := a.OwnerApp.Endpoint()
	stopProcess(a.child, a.pid)
	var focus *FocusReport
	if a.focus != nil {
		r := a.focus.Finish()
		focus = &r
		a.focus = nil
	}
	a.focusFinal = focus
	gone := !processAlive(a.pid)
	if gone {
		a.tracker.Forget(a.pid)
	}
	endpointClosed := endpoint == "" || !probeEndpoint(endpoint)
	var tokenErr error
	if a.ownsToken {
		tokenErr = removeTokenFile(a.tokenFile)
	}
	var helpers []string
	if len(a.spec.HelperProcesses) > 0 {
		h, err := a.guards.running(a.spec.HelperProcesses)
		if err != nil {
			return QuitReport{}, errors.Join(err, tokenErr)
		}
		helpers = h
	}
	return QuitReport{PID: a.pid, ProcessGone: gone, EndpointClosed: endpointClosed, HelpersRunning: helpers, Focus: focus}, tokenErr
}

// removeTokenFile ends the run token's life on disk. A file that stays is an error that names it.
func removeTokenFile(path string) error {
	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return errf("the control token file %s is still on disk: %v", path, err)
	}
	return nil
}

// QuitAtEnd quits when not yet quit and fails the test when that did not go clean. Use it in
// t.Cleanup or a deferred call of a journey.
func (a *App) QuitAtEnd(t TB) {
	t.Helper()
	if a.stopped {
		return
	}
	report, err := a.Quit()
	if err != nil {
		t.Errorf("owner app stop failed: %v", err)
	}
	if !report.ProcessGone && err == nil {
		t.Errorf("owner app stop failed: process %d still runs", report.PID)
	}
}

// QuitIfRunning is the Rust Drop of RunningApp: quit when not yet quit, reporting a failure on
// stderr. Use it where no test is at hand; a journey uses QuitAtEnd.
func (a *App) QuitIfRunning() {
	if a.stopped {
		return
	}
	if _, err := a.Quit(); err != nil {
		os.Stderr.WriteString("owner app stop failed: " + err.Error() + "\n")
	}
}

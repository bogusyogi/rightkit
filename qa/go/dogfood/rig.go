package dogfood

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

type IsolationError struct{ Message string }

func (e IsolationError) Error() string { return e.Message }

type RigOptions struct {
	Exe     string
	Resolve ResolveOptions
	Journal *MutationJournal
	Journey string
	Trust   bool
}

type RigResponse struct {
	Status int
	Body   []byte
	OK     bool
	Secs   float64
}

type CLIResult struct {
	RC      int
	Out     string
	Err     string
	Secs    float64
	Timeout bool
}

type Rig struct {
	T         testing.TB
	SB        *e2e.Sandbox
	Exe       string
	StaleNote string
	Home      string
	StateDir  string
	DB        string
	DaemonLog string
	BaseURL   string
	Token     string
	Journal   *MutationJournal
	Journey   string
	trust     bool
	info      e2e.DaemonInfo
}

func NewRig(t testing.TB, sb *e2e.Sandbox, opts RigOptions) (*Rig, error) {
	t.Helper()
	rig := &Rig{T: t, SB: sb, Journal: opts.Journal, Journey: opts.Journey, trust: opts.Trust}
	if opts.Exe != "" {
		rig.Exe = opts.Exe
	} else {
		exe, note, err := ResolveExeWithNote(opts.Resolve)
		if err != nil {
			return nil, err
		}
		rig.Exe, rig.StaleNote = exe, note
	}
	rig.Home = resolvePath(sb.Home)
	rig.StateDir = filepath.Join(rig.Home, "apps", product.Name)
	rig.DB = filepath.Join(rig.StateDir, "dogfood.db")
	if err := rig.refuseInstalledHome(); err != nil {
		return nil, err
	}
	if err := rig.refuseRealDataHome(); err != nil {
		return nil, err
	}
	return rig, nil
}

func (r *Rig) refuseInstalledHome() error {
	installed := resolvePath(installedRoot())
	if within(r.Home, installed) {
		return IsolationError{fmt.Sprintf("dogfood home must not be the installed root: %s", r.Home)}
	}
	if app := resolvePath(product.MacAppBundle); within(r.Home, app) {
		return IsolationError{fmt.Sprintf("dogfood home must not be under %s: %s", app, r.Home)}
	}
	return nil
}

func (r *Rig) refuseRealDataHome() error {
	real := resolvePath(filepath.Join(filepath.Dir(resolvePath(installedRoot())), product.Vendor))
	if within(r.Home, real) || within(real, r.Home) {
		return IsolationError{fmt.Sprintf("dogfood home overlaps the real data folder %s: %s", real, r.Home)}
	}
	macReal := resolvePath(filepath.Join(userHome(), "Library", "Application Support", product.Vendor))
	if within(r.Home, macReal) || within(macReal, r.Home) {
		return IsolationError{fmt.Sprintf("dogfood home overlaps the real data folder %s: %s", macReal, r.Home)}
	}
	return nil
}

func userHome() string {
	home, _ := os.UserHomeDir()
	return home
}

func (r *Rig) applyEnv() {
	r.SB.Env["RIGHTKIT_SUITE_ROOT"] = r.Home
	r.SB.Env["HOME"] = r.Home
	r.SB.Env["USERPROFILE"] = r.Home
	r.SB.Env["XDG_CONFIG_HOME"] = filepath.Join(r.Home, ".config")
	r.SB.Env[product.KeychainVariable] = "dogfood-" + filepath.Base(r.Home)
}

func (r *Rig) childEnv() map[string]string {
	env := map[string]string{}
	if r.BaseURL != "" && r.Token != "" {
		env[product.DaemonURLVariable] = r.BaseURL
		env[product.DaemonTokenVariable] = r.Token
	}
	return env
}

func (r *Rig) StartDaemon(ready time.Duration) (string, string, error) {
	if r.BaseURL != "" {
		return "", "", fmt.Errorf("daemon already started for this rig")
	}
	if err := os.MkdirAll(r.StateDir, 0o755); err != nil {
		return "", "", err
	}
	r.applyEnv()
	if ready == 0 {
		ready = 90 * time.Second
	}
	info, err := r.SB.TryStartDaemon(e2e.DaemonOptions{DB: r.DB, Binary: r.Exe, NoTrust: !r.trust, Wait: ready})
	if err != nil {
		return "", "", err
	}
	r.info = info
	r.DaemonLog = info.Out
	if expected, observed := resolvePath(r.DB), resolvePath(info.DatabasePath); observed != expected {
		return "", "", IsolationError{fmt.Sprintf("refusing non-isolated daemon db: %s (expected %s)", observed, expected)}
	}
	r.BaseURL = fmt.Sprintf("http://127.0.0.1:%d", info.Port)
	r.Token = info.Token
	return r.BaseURL, r.Token, nil
}

func (r *Rig) DaemonPID() int {
	return r.info.Pid
}

func (r *Rig) StopDaemon(grace time.Duration) {
	if r.BaseURL == "" {
		return
	}
	if grace == 0 {
		grace = 20 * time.Second
	}
	r.rawCLI([]string{"stop"}, grace)
	pid := r.info.Pid
	e2e.WaitUntil(grace, 100*time.Millisecond, func() bool { return !pidAlive(pid) })
	r.BaseURL = ""
}

func (r *Rig) DaemonAlive() bool {
	return r.info.Pid != 0 && pidAlive(r.info.Pid)
}

func (r *Rig) ArtifactIdentity(manifestPath string, repoDir string) (map[string]any, error) {
	identity, err := BinaryIdentityOf(r.Exe)
	if err != nil {
		return nil, err
	}
	artifact := map[string]any{}
	if manifestPath != "" {
		manifest, err := ReadManifest(manifestPath)
		if err != nil {
			return nil, err
		}
		artifact = ArtifactOf(manifest)
	}
	head, _, gitErr := GitState(repoDir)
	if gitErr != nil {
		head = ""
	}
	out := map[string]any{
		"path": r.Exe, "sha256": identity.SHA256, "size": identity.Size, "manifest": nilIfEmpty(manifestPath),
		"sourceRevision": artifact["sourceRevision"], "version": artifact["version"], "head": head,
	}
	if r.StaleNote != "" {
		out["staleOverride"] = []string{r.StaleNote}
	}
	return out, nil
}

func nilIfEmpty(value string) any {
	if value == "" {
		return nil
	}
	return value
}

func (r *Rig) journal(surface string, methodOrArgv any, route string, status any) {
	if r.Journal == nil {
		return
	}
	mutating := false
	switch surface {
	case "http":
		mutating = IsMutatingHTTP(fmt.Sprint(methodOrArgv))
	case "cli":
		mutating = IsMutatingCLI(methodOrArgv.([]string))
	}
	if mutating {
		r.Journal.Record(surface, methodOrArgv, route, status, r.Journey)
	}
}

func (r *Rig) CLI(args []string, timeout time.Duration, stdin string) CLIResult {
	result := r.rawCLIWith(args, timeout, stdin)
	safe := RedactArgv(args)
	var status any = result.RC
	if result.Timeout {
		status = nil
	}
	route := strings.Join(safe[:min(2, len(safe))], " ")
	r.journal("cli", safe, route, status)
	return result
}

func (r *Rig) rawCLI(args []string, timeout time.Duration) CLIResult {
	return r.rawCLIWith(args, timeout, "")
}

func (r *Rig) rawCLIWith(args []string, timeout time.Duration, stdin string) CLIResult {
	if timeout == 0 {
		timeout = 60 * time.Second
	}
	started := time.Now()
	result := r.SB.CLIWith(e2e.CLIOptions{Timeout: timeout, Stdin: stdin, Env: r.childEnv(), Binary: r.Exe}, args...)
	secs := time.Since(started).Seconds()
	if result.TimedOut {
		return CLIResult{RC: -1, Err: "TIMEOUT", Secs: secs, Timeout: true}
	}
	return CLIResult{RC: result.Code, Out: result.Out, Err: result.Err, Secs: secs}
}

func (r *Rig) HTTP(method, path string, body any) RigResponse {
	response := r.rawHTTP(method, path, body, 25*time.Second)
	var status any = response.Status
	if response.Status == 0 {
		status = nil
	}
	r.journal("http", method, path, status)
	return response
}

func (r *Rig) rawHTTP(method, path string, body any, timeout time.Duration) RigResponse {
	if r.BaseURL == "" {
		return RigResponse{Body: []byte("daemon not started")}
	}
	started := time.Now()
	var reader io.Reader
	if body != nil {
		encoded, err := jsonMarshal(body)
		if err != nil {
			return RigResponse{Body: []byte(err.Error())}
		}
		reader = bytes.NewReader(encoded)
	}
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, method, r.BaseURL+path, reader)
	if err != nil {
		return RigResponse{Body: []byte(err.Error())}
	}
	request.Header.Set("content-type", "application/json")
	if r.Token != "" {
		request.Header.Set("authorization", "Bearer "+r.Token)
	}
	response, err := http.DefaultClient.Do(request)
	secs := time.Since(started).Seconds()
	if err != nil {
		message := err.Error()
		return RigResponse{Body: []byte(message[:min(300, len(message))]), Secs: secs}
	}
	defer response.Body.Close()
	ok := response.StatusCode >= 200 && response.StatusCode < 300
	if strings.HasPrefix(response.Header.Get("content-type"), "text/event-stream") {
		return RigResponse{Status: response.StatusCode, Body: []byte("<event-stream>"), OK: true, Secs: secs}
	}
	limit := int64(1 << 20)
	if !ok {
		limit = 4096
	}
	data, _ := io.ReadAll(io.LimitReader(response.Body, limit))
	return RigResponse{Status: response.StatusCode, Body: data, OK: ok, Secs: time.Since(started).Seconds()}
}

func (r *Rig) JSON(response RigResponse) any {
	return DecodeJSON(response.Body)
}

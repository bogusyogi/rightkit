package e2e

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"
)

type Sandbox struct {
	T         testing.TB
	Binary    string
	Root      string
	Home      string
	WS        string
	Env       map[string]string
	Port      int
	Token     string
	DaemonPID int
	Account   *Account

	runAs     *Account
	mu        sync.Mutex
	processes []*exec.Cmd
	trust     map[string][]byte
	stopped   bool

	daemonCmd  *exec.Cmd
	daemonDone chan struct{}
}

type Result struct {
	Code     int
	Out      string
	Err      string
	TimedOut bool
}

func (r Result) Combined() string {
	return r.Out + r.Err
}

func Tail(text string, n int) string {
	if len(text) <= n {
		return text
	}
	return text[len(text)-n:]
}

func Expect(t testing.TB, condition bool, format string, args ...any) {
	t.Helper()
	if !condition {
		t.Fatalf(format, args...)
	}
}

func New(t testing.TB) *Sandbox {
	t.Helper()
	account := claimTester(t)
	if account == nil {
		account = claimAccount(t)
	}
	root, err := os.MkdirTemp("", product.TempPrefix)
	if err != nil {
		account.release()
		t.Fatalf("sandbox root: %v", err)
	}
	os.Chmod(root, 0o755)
	s := &Sandbox{
		T:       t,
		Binary:  Binary(),
		Root:    root,
		Home:    filepath.Join(root, "home"),
		WS:      filepath.Join(root, "ws"),
		Account: account,
		runAs:   account,
	}
	os.MkdirAll(s.Home, 0o755)
	os.MkdirAll(s.WS, 0o755)
	if account.tester {
		account.Home = s.Home
	}
	s.Env = map[string]string{
		"PATH":            envOr("PATH", "/usr/bin:/bin"),
		"HOME":            s.Home,
		"XDG_CONFIG_HOME": filepath.Join(s.Home, ".config"),
		"XDG_DATA_HOME":   filepath.Join(s.Home, ".local", "share"),
		"XDG_CACHE_HOME":  filepath.Join(s.Home, ".cache"),
		"TERM":            "xterm-256color",
	}
	for name, value := range platformEnv(s.Home) {
		s.Env[name] = value
	}
	for name, value := range testerEnv(account) {
		s.Env[name] = value
	}
	s.snapshotTrust()
	t.Cleanup(s.Stop)
	s.stopLeftoverDaemon()
	s.Git("init", "-q")
	return s
}

func NewProvider(t testing.TB) *Sandbox {
	t.Helper()
	key := ProviderKey()
	if key == "" {
		t.Skipf("%s is not set", product.KeyVariable)
	}
	s := New(t)
	s.Env[product.KeyVariable] = key
	s.WriteFile(product.RouteFile, product.RouteTOML())
	return s
}

func envOr(name, fallback string) string {
	if value := os.Getenv(name); value != "" {
		return value
	}
	return fallback
}

func (s *Sandbox) trustPaths() []string {
	return []string{
		filepath.Join(s.Account.Home, ".local", "share", product.Vendor, product.Name, product.TrustStore),
		filepath.Join(s.Account.Home, "Library", "Application Support", product.Vendor, product.Name, product.TrustStore),
		filepath.Join(s.Account.StateRoot(), product.TrustStore),
	}
}

func (s *Sandbox) snapshotTrust() {
	s.trust = map[string][]byte{}
	for _, path := range s.trustPaths() {
		if data, err := os.ReadFile(path); err == nil {
			s.trust[path] = data
		} else {
			s.trust[path] = nil
		}
	}
}

func (s *Sandbox) restoreTrust() {
	for path, before := range s.trust {
		if before == nil {
			os.Remove(path)
			continue
		}
		if now, err := os.ReadFile(path); err != nil || !bytes.Equal(now, before) {
			os.MkdirAll(filepath.Dir(path), 0o755)
			os.WriteFile(path, before, 0o600)
			if s.Account.Switched() {
				os.Lchown(path, s.Account.UID, s.Account.GID)
			}
		}
	}
}

func (s *Sandbox) stopLeftoverDaemon() {
	result := s.CLIWith(CLIOptions{Timeout: 30 * time.Second}, "status")
	var status struct {
		Running bool `json:"running"`
	}
	if json.Unmarshal([]byte(result.Out), &status) == nil && status.Running {
		s.CLIWith(CLIOptions{Timeout: 60 * time.Second}, "stop", "--yes")
	}
}

func (s *Sandbox) Path(rel string) string {
	return filepath.Join(s.WS, filepath.FromSlash(rel))
}

func (s *Sandbox) WriteFile(rel, content string) string {
	s.T.Helper()
	path := s.Path(rel)
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		s.T.Fatalf("mkdir for %s: %v", rel, err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		s.T.Fatalf("write %s: %v", rel, err)
	}
	s.runAs.own(path)
	return path
}

func (s *Sandbox) Own(path string) {
	s.runAs.own(path)
}

func ProcessAlive(pid int) bool {
	return processAlive(pid)
}

func KillGroup(pid int) {
	killGroup(pid)
}

func (s *Sandbox) ReadFile(rel string) (string, bool) {
	data, err := os.ReadFile(s.Path(rel))
	if err != nil {
		return "", false
	}
	return string(data), true
}

func (s *Sandbox) Exists(rel string) bool {
	_, err := os.Stat(s.Path(rel))
	return err == nil
}

func (s *Sandbox) environ(extra map[string]string) []string {
	merged := map[string]string{}
	for k, v := range s.Env {
		merged[k] = v
	}
	for k, v := range extra {
		merged[k] = v
	}
	keys := make([]string, 0, len(merged))
	for k := range merged {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	env := make([]string, 0, len(keys))
	for _, k := range keys {
		env = append(env, k+"="+merged[k])
	}
	return env
}

func (s *Sandbox) prepare(cmd *exec.Cmd, newSession bool) {
	s.runAs.own(s.Root)
	s.runAs.apply(cmd, newSession)
}

func (s *Sandbox) Command(name string, args ...string) *exec.Cmd {
	cmd := exec.Command(name, args...)
	cmd.Dir = s.WS
	cmd.Env = s.environ(nil)
	s.prepare(cmd, true)
	return cmd
}

func (s *Sandbox) Git(args ...string) string {
	s.T.Helper()
	cmd := s.Command("git", args...)
	out, err := cmd.CombinedOutput()
	if err != nil {
		s.T.Fatalf("git %s: %v: %s", strings.Join(args, " "), err, out)
	}
	return string(out)
}

func (s *Sandbox) GitIn(dir string, args ...string) (string, error) {
	cmd := s.Command("git", args...)
	cmd.Dir = dir
	out, err := cmd.CombinedOutput()
	return string(out), err
}

type CLIOptions struct {
	Timeout time.Duration
	Stdin   string
	Reader  io.Reader
	Dir     string
	Env     map[string]string
	Binary  string
}

func (s *Sandbox) CLI(args ...string) Result {
	return s.CLIWith(CLIOptions{}, args...)
}

func (s *Sandbox) CLIWith(opts CLIOptions, args ...string) Result {
	timeout := opts.Timeout
	if timeout == 0 {
		timeout = 120 * time.Second
	}
	binary := opts.Binary
	if binary == "" {
		binary = s.Binary
	}
	cmd := exec.Command(binary, args...)
	cmd.Dir = s.WS
	if opts.Dir != "" {
		cmd.Dir = opts.Dir
	}
	cmd.Env = s.environ(opts.Env)
	if opts.Reader != nil {
		cmd.Stdin = opts.Reader
	} else if opts.Stdin != "" {
		cmd.Stdin = strings.NewReader(opts.Stdin)
	}
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	s.prepare(cmd, true)
	if err := cmd.Start(); err != nil {
		return Result{Code: -1, Err: err.Error()}
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	select {
	case err := <-done:
		code := 0
		if err != nil {
			var exit *exec.ExitError
			if errors.As(err, &exit) {
				code = exit.ExitCode()
			} else {
				code = -1
			}
		}
		return Result{Code: code, Out: stdout.String(), Err: stderr.String()}
	case <-time.After(timeout):
		killGroup(cmd.Process.Pid)
		<-done
		return Result{Code: -1, Out: stdout.String(), Err: stderr.String(), TimedOut: true}
	}
}

func (s *Sandbox) Track(cmd *exec.Cmd) {
	s.mu.Lock()
	s.processes = append(s.processes, cmd)
	s.mu.Unlock()
}

func (s *Sandbox) Start(cmd *exec.Cmd) error {
	if err := cmd.Start(); err != nil {
		return err
	}
	s.Track(cmd)
	return nil
}

type DaemonInfo struct {
	Port         int    `json:"Port"`
	Token        string `json:"Token"`
	Pid          int    `json:"Pid"`
	DatabasePath string `json:"DatabasePath"`
	Raw          map[string]any
	Out          string
}

func FreePort(t testing.TB) int {
	t.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("free port: %v", err)
	}
	defer listener.Close()
	return listener.Addr().(*net.TCPAddr).Port
}

type DaemonOptions struct {
	Port    int
	DB      string
	NoTrust bool
	Extra   []string
	Env     map[string]string
	Binary  string
	Wait    time.Duration
}

func (s *Sandbox) StartDaemon(port int, extra ...string) DaemonInfo {
	s.T.Helper()
	return s.StartDaemonWith(DaemonOptions{Port: port, Extra: extra})
}

func (s *Sandbox) StartDaemonWith(opts DaemonOptions) DaemonInfo {
	s.T.Helper()
	info, err := s.TryStartDaemon(opts)
	if err != nil {
		s.T.Fatal(err)
	}
	return info
}

func (s *Sandbox) TryStartDaemon(opts DaemonOptions) (DaemonInfo, error) {
	if !opts.NoTrust {
		s.TrustWorkspace()
	}
	port := opts.Port
	if port == 0 {
		port = FreePort(s.T)
	}
	args := []string{"serve", "--port", fmt.Sprint(port)}
	if opts.DB != "" {
		args = append(args, "--db", opts.DB)
	}
	args = append(args, opts.Extra...)
	binary := opts.Binary
	if binary == "" {
		binary = s.Binary
	}
	outPath := filepath.Join(s.Root, fmt.Sprintf("daemon-%d.out", port))
	out, err := os.Create(outPath)
	if err != nil {
		return DaemonInfo{}, err
	}
	cmd := exec.Command(binary, args...)
	cmd.Dir = s.WS
	cmd.Env = s.environ(opts.Env)
	cmd.Stdout = out
	cmd.Stderr = io.Discard
	s.prepare(cmd, true)
	if err := cmd.Start(); err != nil {
		out.Close()
		return DaemonInfo{}, fmt.Errorf("start daemon: %w", err)
	}
	out.Close()
	s.Track(cmd)
	done := make(chan struct{})
	go func() {
		cmd.Wait()
		close(done)
	}()
	s.mu.Lock()
	s.daemonCmd, s.daemonDone = cmd, done
	s.mu.Unlock()
	wait := opts.Wait
	if wait == 0 {
		wait = 30 * time.Second
	}
	deadline := time.Now().Add(wait)
	exited := false
	for !exited && time.Now().Before(deadline) {
		select {
		case <-done:
			exited = true
		default:
		}
		data, _ := os.ReadFile(outPath)
		if line, _, found := strings.Cut(string(data), "\n"); found && strings.TrimSpace(line) != "" {
			var info DaemonInfo
			if err := json.Unmarshal([]byte(line), &info); err != nil {
				return DaemonInfo{}, fmt.Errorf("daemon discovery line is not JSON: %q", line)
			}
			json.Unmarshal([]byte(line), &info.Raw)
			info.Out = outPath
			s.Port, s.Token, s.DaemonPID = info.Port, info.Token, info.Pid
			return info, nil
		}
		if !exited {
			time.Sleep(100 * time.Millisecond)
		}
	}
	data, _ := os.ReadFile(outPath)
	return DaemonInfo{}, fmt.Errorf("the daemon printed no discovery record within %s: %q", wait, Tail(string(data), 400))
}

func (s *Sandbox) DaemonExitCode(wait time.Duration) (int, bool) {
	s.mu.Lock()
	cmd, done := s.daemonCmd, s.daemonDone
	s.mu.Unlock()
	if cmd == nil {
		return 0, false
	}
	select {
	case <-done:
	case <-time.After(wait):
		return 0, false
	}
	return cmd.ProcessState.ExitCode(), true
}

func (s *Sandbox) StopDaemon() {
	s.T.Helper()
	result := s.CLIWith(CLIOptions{Timeout: 60 * time.Second}, "stop", "--yes")
	Expect(s.T, result.Code == 0, "stop failed (%d): %q", result.Code, Tail(result.Err, 200))
	pid := s.DaemonPID
	s.DaemonPID = 0
	deadline := time.Now().Add(30 * time.Second)
	for pid != 0 && processAlive(pid) && time.Now().Before(deadline) {
		time.Sleep(100 * time.Millisecond)
	}
	Expect(s.T, pid == 0 || !processAlive(pid), "daemon pid %d still alive 30 s after stop", pid)
}

type Response struct {
	Status int
	Body   []byte
	Header http.Header
}

func (r Response) Text() string {
	return string(r.Body)
}

func (r Response) Decode(t testing.TB, into any) {
	t.Helper()
	if err := json.Unmarshal(r.Body, into); err != nil {
		t.Fatalf("response (status %d) is not the expected JSON: %v: %s", r.Status, err, Tail(r.Text(), 400))
	}
}

func (r Response) Object(t testing.TB) map[string]any {
	t.Helper()
	var decoded map[string]any
	r.Decode(t, &decoded)
	return decoded
}

func (r Response) Array(t testing.TB) []any {
	t.Helper()
	var decoded []any
	r.Decode(t, &decoded)
	return decoded
}

func (r Response) JSON() any {
	var decoded any
	if json.Unmarshal(r.Body, &decoded) != nil {
		return nil
	}
	return decoded
}

type HTTPOptions struct {
	Token   *string
	Timeout time.Duration
	Header  map[string]string
	Raw     bool
	Port    int
}

func NoToken() *string {
	empty := ""
	return &empty
}

func WithToken(token string) *string {
	return &token
}

func (s *Sandbox) HTTP(method, path string, body any) Response {
	s.T.Helper()
	response, err := s.TryHTTP(method, path, body, HTTPOptions{})
	if err != nil {
		s.T.Fatalf("%s %s: %v", method, path, err)
	}
	return response
}

func (s *Sandbox) Get(path string) Response {
	s.T.Helper()
	return s.HTTP("GET", path, nil)
}

func (s *Sandbox) TryHTTP(method, path string, body any, opts HTTPOptions) (Response, error) {
	timeout := opts.Timeout
	if timeout == 0 {
		timeout = 20 * time.Second
	}
	var reader io.Reader
	contentType := ""
	switch value := body.(type) {
	case nil:
	case []byte:
		reader = bytes.NewReader(value)
		contentType = "application/json"
	case json.RawMessage:
		reader = bytes.NewReader(value)
		contentType = "application/json"
	default:
		encoded, err := json.Marshal(value)
		if err != nil {
			return Response{}, err
		}
		reader = bytes.NewReader(encoded)
		contentType = "application/json"
	}
	port := opts.Port
	if port == 0 {
		port = s.Port
	}
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, method, fmt.Sprintf("http://127.0.0.1:%d%s", port, path), reader)
	if err != nil {
		return Response{}, err
	}
	if contentType != "" {
		request.Header.Set("content-type", contentType)
	}
	token := s.Token
	if opts.Token != nil {
		token = *opts.Token
	}
	if token != "" {
		request.Header.Set("Authorization", "Bearer "+token)
	}
	for k, v := range opts.Header {
		request.Header.Set(k, v)
	}
	client := &http.Client{Timeout: timeout, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	response, err := client.Do(request)
	if err != nil {
		return Response{}, err
	}
	defer response.Body.Close()
	data, err := io.ReadAll(response.Body)
	if err != nil {
		return Response{Status: response.StatusCode, Body: data, Header: response.Header}, err
	}
	return Response{Status: response.StatusCode, Body: data, Header: response.Header}, nil
}

func (s *Sandbox) Unprivileged() {
	s.T.Helper()
	if s.runAs.Switched() {
		return
	}
	if os.Geteuid() != 0 {
		return
	}
	name := envOr(product.UserVariable, "nobody")
	account, err := lookupAccountFor(name)
	if err != nil {
		s.T.Skipf("running as root and the unprivileged user %q does not exist, so the browser cannot keep its own sandbox", name)
	}
	if account.UID == 0 {
		s.T.Skipf("%s=%q is root, so the browser cannot keep its own sandbox", product.UserVariable, name)
	}
	real, _ := filepath.EvalSymlinks(s.Binary)
	for part := real; ; part = filepath.Dir(part) {
		info, err := os.Stat(part)
		if err != nil {
			s.T.Skipf("%s is not reachable by %q", part, name)
		}
		mode := info.Mode().Perm()
		if mode&0o001 == 0 || (part == real && mode&0o004 == 0) {
			s.T.Skipf("%s is not reachable by the unprivileged user %q, so the browser cannot keep its own sandbox", part, name)
		}
		if parent := filepath.Dir(part); parent == part {
			break
		}
	}
	s.runAs = account
	s.Account = account
	s.snapshotTrust()
	s.stopLeftoverDaemon()
}

func (s *Sandbox) RunsAs() *Account {
	return s.runAs
}

func (s *Sandbox) Stop() {
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		return
	}
	s.stopped = true
	processes := s.processes
	s.mu.Unlock()
	if os.Getenv(product.SharedDaemonVariable) != "1" {
		s.CLIWith(CLIOptions{Timeout: 30 * time.Second}, "stop", "--yes")
	}
	if s.DaemonPID != 0 && processAlive(s.DaemonPID) {
		signalProcess(s.DaemonPID, syscall.SIGTERM)
		deadline := time.Now().Add(5 * time.Second)
		for processAlive(s.DaemonPID) && time.Now().Before(deadline) {
			time.Sleep(100 * time.Millisecond)
		}
		if processAlive(s.DaemonPID) {
			signalProcess(s.DaemonPID, syscall.SIGKILL)
		}
	}
	for _, cmd := range processes {
		if cmd.Process != nil {
			killGroup(cmd.Process.Pid)
		}
	}
	s.restoreTrust()
	os.RemoveAll(s.Root)
	s.Account.release()
}

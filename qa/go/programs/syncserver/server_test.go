// Package syncserver_test drives the built rightkit-vault-sync-server over HTTP, each on a new folder and a free port.
package syncserver_test

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/programs"
)

func TestMain(m *testing.M) { os.Exit(programs.Main(m)) }

const (
	jwtSecret   = "made-up-jwt-secret-of-this-test-0123456789"
	claimSecret = "made-up-claim-secret-of-this-test-0123456789"
	origin      = "https://api.example.com"
)

type settings map[string]string

// with is a copy with one setting changed.
func (s settings) with(name, value string) settings {
	c := maps.Clone(s)
	c[name] = value
	return c
}

func valid(dir string) settings {
	return settings{
		"SELFHOST_DATA_DIR": dir, "SELFHOST_HOST": "127.0.0.1", "SELFHOST_PORT": "0", "SELFHOST_PUBLIC_ORIGIN": origin,
		"SYNC_JWT_SECRET": jwtSecret, "ALLOWED_APPS": "ward", "RECOVERY_APP": "ward", "DEPLOYMENT_MODE": "single-owner",
		"ENROLMENT_CLAIM_SECRET": claimSecret,
	}
}

// command has the given settings and no other setting of this computer.
func command(t *testing.T, s settings) *exec.Cmd {
	t.Helper()
	cmd := exec.Command(programs.Path(t, "rightkit-vault-sync-server"))
	cmd.Env = []string{"PATH=" + os.Getenv("PATH"), "SYSTEMROOT=" + os.Getenv("SYSTEMROOT"), "TEMP=" + os.TempDir(), "TMPDIR=" + os.TempDir()}
	for name, value := range s {
		cmd.Env = append(cmd.Env, name+"="+value)
	}
	return cmd
}

// refused runs a server that must not start, and is what it said. No secret may be in that.
func refused(t *testing.T, s settings) string {
	t.Helper()
	cmd := command(t, s)
	over := time.AfterFunc(20*time.Second, func() {
		if cmd.Process != nil {
			_ = cmd.Process.Kill()
		}
	})
	defer over.Stop()
	out := programs.Run(t, cmd)
	if out.Code != 1 || out.Stdout != "" {
		t.Errorf("exit %d, want a refusal; printed %q", out.Code, out.Stdout)
	}
	for _, secret := range []string{s["SYNC_JWT_SECRET"], s["ENROLMENT_CLAIM_SECRET"]} {
		if secret != "" && strings.Contains(out.Stderr, secret) {
			t.Error("a secret is in the message")
		}
	}
	return out.Stderr
}

type server struct {
	addr  string
	ready map[string]any
	cmd   *exec.Cmd
	ended chan error
}

func start(t *testing.T, s settings) *server {
	t.Helper()
	cmd := command(t, s)
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	var said bytes.Buffer
	cmd.Stderr = &said
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	line := make(chan string, 1)
	ended := make(chan error, 1)
	go func() {
		out := bufio.NewReader(stdout)
		first, _ := out.ReadString('\n')
		line <- first
		_, _ = io.Copy(io.Discard, out)
		ended <- cmd.Wait()
		close(ended)
	}()
	r := &server{cmd: cmd, ended: ended}
	t.Cleanup(func() { _ = cmd.Process.Kill(); <-ended })
	select {
	case first := <-line:
		if err := json.Unmarshal([]byte(first), &r.ready); err != nil || r.ready["event"] != "sync.selfhost.listening" {
			_ = cmd.Process.Kill()
			<-ended
			t.Fatalf("the server did not start: printed %q, said %s", first, said.String())
		}
	case <-time.After(30 * time.Second):
		t.Fatal("the server was not ready in 30 s")
	}
	r.addr = net.JoinHostPort(fmt.Sprint(r.ready["host"]), fmt.Sprintf("%.0f", r.ready["port"]))
	return r
}

// stop asks the server to end, as a service manager does, and waits at most limit. Windows has no such signal for a
// process without a console, so there it is ended.
func (r *server) stop(t *testing.T, limit time.Duration) {
	t.Helper()
	ask := r.cmd.Process.Kill
	if runtime.GOOS != "windows" {
		ask = func() error { return r.cmd.Process.Signal(syscall.SIGTERM) }
	}
	if err := ask(); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-r.ended:
		if err != nil && runtime.GOOS != "windows" {
			t.Errorf("the server ended with %v", err)
		}
	case <-time.After(limit):
		t.Fatalf("the server still ran %s after it was asked to end", limit)
	}
}

type answer struct {
	status int
	header http.Header
	body   struct {
		Token, Audience string
		Error           struct{ Code string }
	}
}

var client = &http.Client{Timeout: 30 * time.Second, Transport: &http.Transport{DisableKeepAlives: true}}

func (r *server) send(t *testing.T, method, path string, header map[string]string, body []byte) answer {
	t.Helper()
	req, err := http.NewRequest(method, "http://"+r.addr+path, bytes.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range header {
		req.Header.Set(name, value)
	}
	res, err := client.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	return read(t, res)
}

func read(t *testing.T, res *http.Response) answer {
	t.Helper()
	defer res.Body.Close()
	text, err := io.ReadAll(res.Body)
	if err != nil {
		t.Fatal(err)
	}
	got := answer{status: res.StatusCode, header: res.Header}
	_ = json.Unmarshal(text, &got.body)
	return got
}

func encoded(t *testing.T, value any) []byte {
	t.Helper()
	text, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	return text
}

// claim makes a new device the owner's first one, and is that device and what proves it from then on.
func (r *server) claim(t *testing.T) (device, string) {
	t.Helper()
	d := newDevice(t)
	got := r.send(t, "POST", "/v2/owner/claim", map[string]string{"Authorization": "Claim " + claimSecret, "Content-Type": "application/json"},
		encoded(t, map[string]any{"app": "ward", "entry": d.firstEntry("alice")}))
	if got.status != 201 || got.body.Token == "" {
		t.Fatalf("the claim was answered %d %s", got.status, got.body.Error.Code)
	}
	return d, "Bearer " + got.body.Token
}

func upload(auth string, body []byte) map[string]string {
	sum := sha256.Sum256(body)
	return map[string]string{"Authorization": auth, "X-Rightkit-Sha256": hex.EncodeToString(sum[:])}
}

func TestAWrongSettingStopsTheStartAndIsNamed(t *testing.T) {
	good := valid(t.TempDir())
	for name, values := range map[string][]string{
		"SELFHOST_DATA_DIR": {""},
		"SYNC_JWT_SECRET":   {"made-up-but-too-short"},
		"SELFHOST_PUBLIC_ORIGIN": {"", "http://example.com", "https://example.com/path", "https://example.com?q=1", "https://example.com#frag",
			"https://user:pass@example.com", "ftp://example.com"},
		"SELFHOST_PORT":             {"-1", "65536", "not-a-port"},
		"ALLOWED_APPS":              {"   "},
		"DEPLOYMENT_MODE":           {"clustered"},
		"SELFHOST_COMPACT_HOURS":    {"0", "745", "abc"},
		"SELFHOST_CLIENT_IP_HEADER": {"bad header!"},
		"SHARD_COUNT":               {"4"},
	} {
		for _, value := range values {
			if said := refused(t, good.with(name, value)); !strings.Contains(said, name) {
				t.Errorf("%s=%q: said %q", name, value, said)
			}
		}
	}
}

// What an older version left would be served as an empty vault.
func TestAFolderOfAnOlderLayoutIsRefusedAndLeftAlone(t *testing.T) {
	for _, file := range []string{"shard-1.sqlite", "blobs/abc.blob", "blobs/abc.key"} {
		dir := t.TempDir()
		path := filepath.Join(dir, filepath.FromSlash(file))
		if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte("old"), 0o600); err != nil {
			t.Fatal(err)
		}
		if said := refused(t, valid(dir)); !strings.Contains(said, filepath.Base(file)) {
			t.Errorf("%s: said %q", file, said)
		}
		if left, err := os.ReadFile(path); err != nil || string(left) != "old" {
			t.Errorf("%s was changed: %q, %v", file, left, err)
		}
	}
}

func TestWithoutAnAddressOnlyThisComputerReachesItOnPort8787(t *testing.T) {
	s := valid(t.TempDir())
	delete(s, "SELFHOST_HOST")
	if host := start(t, s).ready["host"]; host != "127.0.0.1" {
		t.Errorf("it listens on %v", host)
	}
	// The port is taken, by this test or by another program, so a server that picks it cannot start.
	if taken, err := net.Listen("tcp", "127.0.0.1:8787"); err == nil {
		defer taken.Close()
	}
	s = valid(t.TempDir())
	delete(s, "SELFHOST_PORT")
	refused(t, s)
}

// The address a device signs is the one in the settings, in one spelling, whatever the request says.
func TestADeviceIsAskedToSignTheServersOwnAddress(t *testing.T) {
	for given, want := range map[string]string{
		"https://Sync.Example.COM:443": "https://sync.example.com",
		"http://127.0.0.1:8787":        "http://127.0.0.1:8787",
		"http://localhost:80":          "http://localhost",
		"http://[::1]:9000":            "http://[::1]:9000",
	} {
		r := start(t, valid(t.TempDir()).with("SELFHOST_PUBLIC_ORIGIN", given))
		d, _ := r.claim(t)
		got := r.send(t, "POST", "/v2/device/challenge", map[string]string{"Content-Type": "application/json", "X-Forwarded-Host": "attacker.example"},
			encoded(t, map[string]any{"account": "alice", "device": d.id}))
		if got.status != 200 || got.body.Audience != want {
			t.Errorf("%s: %d, %q, want %q", given, got.status, got.body.Audience, want)
		}
	}
}

func TestOneFolderIsServedOnceAtATime(t *testing.T) {
	s := valid(t.TempDir())
	first := start(t, s)
	if said := refused(t, s); !strings.Contains(said, ".selfhost.lock") {
		t.Errorf("the second server said %q", said)
	}
	first.stop(t, 15*time.Second)
	if got := start(t, s).send(t, "GET", "/v2/sync/health", nil, nil); got.status != 200 {
		t.Errorf("after the first ended, health is %d", got.status)
	}
}

func TestOnlyTheServersUserCanReadItsFolder(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("Windows has no such modes")
	}
	dir := t.TempDir()
	if err := os.Chmod(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	r := start(t, valid(dir))
	_, auth := r.claim(t)
	body := []byte("a made-up file")
	const file = "0123456789abcdef0123456789abcdef"
	if got := r.send(t, "POST", "/v2/files/"+file, upload(auth, body), body); got.status != 200 {
		t.Fatalf("the upload was answered %d %s", got.status, got.body.Error.Code)
	}
	for path, want := range map[string]os.FileMode{
		"": 0o700, "blobs": 0o700, "blobs/ward/alice/v2-files": 0o700,
		".selfhost.lock": 0o600, "blobs/.commit-order": 0o600, "blobs/ward/alice/v2-files/" + file: 0o600,
	} {
		info, err := os.Stat(filepath.Join(dir, path))
		if err != nil {
			t.Error(err)
		} else if info.Mode().Perm() != want {
			t.Errorf("%q has mode %o, want %o", path, info.Mode().Perm(), want)
		}
	}
}

// dial sends text as it is, and is the open connection.
func (r *server) dial(t *testing.T, text string) net.Conn {
	t.Helper()
	conn, err := net.Dial("tcp", r.addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if _, err := conn.Write([]byte(text)); err != nil {
		t.Fatal(err)
	}
	return conn
}

func TestABodyOverTheLimitIsRefusedByItsLengthOrWhileItIsRead(t *testing.T) {
	r := start(t, valid(t.TempDir()))
	_, auth := r.claim(t)
	head := "POST /v2/sync/roster HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\nAuthorization: " + auth + "\r\n"
	for name, rest := range map[string]string{
		"a length of 999999":  "Content-Length: 999999\r\n\r\n{}",
		"17 KiB in one chunk": "Transfer-Encoding: chunked\r\n\r\n4400\r\n" + strings.Repeat(" ", 17*1024) + "\r\n0\r\n\r\n",
	} {
		conn := r.dial(t, head+rest)
		_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second)) // the first body never ends
		res, err := http.ReadResponse(bufio.NewReader(conn), nil)
		if err != nil {
			t.Errorf("%s: %v", name, err)
			continue
		}
		if got := read(t, res); got.status != 413 || got.body.Error.Code != "body_too_large" {
			t.Errorf("%s: %d %s", name, got.status, got.body.Error.Code)
		}
	}
}

// guess tries a wrong claim secret until the server refuses more, and is how many it took. The server counts by the
// minute of the clock, so it does not begin in the last seconds of one.
func (r *server) guess(t *testing.T, header func(i int) map[string]string) int {
	t.Helper()
	if second := time.Now().Second(); second >= 50 {
		time.Sleep(time.Duration(61-second) * time.Second)
	}
	for i := range 25 {
		h := header(i)
		h["Authorization"] = "Claim a-wrong-secret-that-is-long-enough-0123456789"
		got := r.send(t, "POST", "/v2/owner/claim", h, []byte("{}"))
		if got.status == 429 {
			if got.header.Get("Retry-After") == "" {
				t.Error("it does not say when to try again")
			}
			return i
		}
		if got.status != 401 {
			t.Fatalf("a wrong secret was answered %d %s", got.status, got.body.Error.Code)
		}
	}
	return -1
}

func TestGuessesAreCountedByTheRealAddress(t *testing.T) {
	r := start(t, valid(t.TempDir()))
	invented := func(i int) map[string]string {
		return map[string]string{"Cf-Connecting-Ip": fmt.Sprintf("203.0.113.%d", i+1)}
	}
	if n := r.guess(t, invented); n != 10 {
		t.Errorf("refused after %d guesses with invented addresses, want 10", n)
	}

	// Behind a proxy the last address counts: the proxy wrote it, and what comes before is the caller's.
	r = start(t, valid(t.TempDir()).with("SELFHOST_CLIENT_IP_HEADER", "x-forwarded-for"))
	from := func(last string) func(int) map[string]string {
		return func(i int) map[string]string {
			return map[string]string{"X-Forwarded-For": fmt.Sprintf("10.0.0.%d, %s", i+1, last)}
		}
	}
	if n := r.guess(t, from("198.51.100.1")); n != 10 {
		t.Errorf("refused after %d guesses from one address, want 10", n)
	}
	if n := r.guess(t, from("198.51.100.2")); n != 10 {
		t.Errorf("another address was refused after %d guesses, want 10 of its own", n)
	}
}

// closed waits until the server closes conn without a further answer, and is how long that took.
func closed(t *testing.T, conn net.Conn, limit time.Duration) time.Duration {
	t.Helper()
	began := time.Now()
	_ = conn.SetReadDeadline(began.Add(limit))
	rest, err := io.ReadAll(conn)
	var timeout net.Error
	if errors.As(err, &timeout) && timeout.Timeout() {
		t.Errorf("the connection was still open after %s", limit)
	}
	if len(rest) != 0 {
		t.Errorf("the server answered an unfinished request: %q", rest)
	}
	return time.Since(began)
}

const health = "GET /v2/sync/health HTTP/1.1\r\nHost: x\r\n"

func TestAnUnfinishedRequestHeadIsCutOff(t *testing.T) {
	t.Parallel()
	r := start(t, valid(t.TempDir()))
	t.Run("the first request", func(t *testing.T) {
		t.Parallel()
		closed(t, r.dial(t, health), 20*time.Second)
	})
	t.Run("a later request", func(t *testing.T) {
		t.Parallel()
		conn := r.dial(t, health+"\r\n")
		in := bufio.NewReader(conn)
		res, err := http.ReadResponse(in, nil)
		if err != nil {
			t.Fatal(err)
		}
		if got := read(t, res); got.status != 200 || in.Buffered() != 0 {
			t.Fatalf("health is %d", got.status)
		}
		if _, err := conn.Write([]byte(health)); err != nil {
			t.Fatal(err)
		}
		// Sooner than an idle connection, which ends after 30 s.
		closed(t, conn, 20*time.Second)
	})
}

// A connection that never signs in is not kept for ever by asking for the health.
func TestAStrangersConnectionEndsAfterAMinute(t *testing.T) {
	t.Parallel()
	r := start(t, valid(t.TempDir()))
	conn := r.dial(t, "")
	in := bufio.NewReader(conn)
	began := time.Now()
	answered := false
	checkEnd := func(err error) {
		t.Helper()
		var netErr net.Error
		if errors.As(err, &netErr) && netErr.Timeout() {
			t.Fatalf("deadline expired without observing connection close: %v", err)
		}
		if !errors.Is(err, io.EOF) && !errors.Is(err, syscall.ECONNRESET) && !errors.Is(err, syscall.EPIPE) {
			t.Fatalf("unexpected connection error: %v", err)
		}
		elapsed := time.Since(began)
		if !answered || elapsed < 55*time.Second || elapsed > 80*time.Second {
			t.Fatalf("connection ended after %s, health answered=%t", elapsed, answered)
		}
		if got := r.send(t, "GET", "/v2/sync/health", nil, nil); got.status != 200 {
			t.Fatalf("fresh connection returned %d after the old connection ended", got.status)
		}
	}
	for time.Since(began) < 80*time.Second {
		if err := conn.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.Write([]byte(health + "\r\n")); err != nil {
			checkEnd(err)
			return
		}
		// ReadResponse reports unexpected EOF even when the peer closed
		// before any response bytes. Only accept a close between responses.
		if _, err := in.Peek(1); err != nil {
			checkEnd(err)
			return
		}
		res, err := http.ReadResponse(in, nil)
		if err != nil {
			t.Fatalf("incomplete health response: %v", err)
		}
		if got := read(t, res); got.status != 200 {
			t.Fatalf("health returned %d", got.status)
		}
		answered = true
		time.Sleep(4 * time.Second)
	}
	t.Error("it was still open after 80 s")
}

func TestStalledUploadsNeitherStarveTheServerNorKeepItFromEnding(t *testing.T) {
	t.Parallel()
	r := start(t, valid(t.TempDir()))
	_, auth := r.claim(t)
	// The server accepts the body only after reserving a slot. Wait for
	// each admission so a smaller limit cannot look like four busy slots.
	var stalled [4]net.Conn
	for i := range stalled {
		conn := r.dial(t, fmt.Sprintf("POST /v2/files/%032x HTTP/1.1\r\nHost: x\r\nAuthorization: %s\r\nExpect: 100-continue\r\nContent-Length: 100\r\nX-Rightkit-Sha256: %064x\r\n\r\n", i+1, auth, 5))
		if err := conn.SetReadDeadline(time.Now().Add(5 * time.Second)); err != nil {
			t.Fatal(err)
		}
		res, err := http.ReadResponse(bufio.NewReader(conn), nil)
		if err != nil {
			t.Fatalf("upload %d waiting for admission: %v", i+1, err)
		}
		res.Body.Close()
		if res.StatusCode != http.StatusContinue {
			t.Fatalf("upload %d returned %d before the body, want 100", i+1, res.StatusCode)
		}
		stalled[i] = conn
	}
	body := []byte("a made-up file")
	send := func() answer {
		return r.send(t, "POST", fmt.Sprintf("/v2/files/%032x", 5), upload(auth, body), body)
	}
	if got := send(); got.status != 503 || got.body.Error.Code != "server_busy" {
		t.Fatalf("fifth upload returned %d %s, want 503 server_busy", got.status, got.body.Error.Code)
	}
	if got := r.send(t, "GET", "/v2/sync/health", nil, nil); got.status != 200 {
		t.Errorf("health is %d while uploads stall", got.status)
	}
	stalled[0].Close()
	// Allow the server to observe the closed socket before the retry.
	for deadline := time.Now().Add(5 * time.Second); ; {
		got := send()
		if got.status == 200 {
			break
		}
		if got.status != 503 || got.body.Error.Code != "server_busy" || time.Now().After(deadline) {
			t.Fatalf("after releasing one slot, upload returned %d %s, want 200", got.status, got.body.Error.Code)
		}
		time.Sleep(100 * time.Millisecond)
	}
	// It waits 10 s for what is under way.
	r.stop(t, 15*time.Second)
}

//go:build windows || linux || darwin

package installed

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
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"sort"
	"strings"
	"syscall"
	"time"
)

// UniqueRoots makes paths absolute and drops empty ones and repeats.
func UniqueRoots(paths ...string) ([]string, error) {
	var out []string
	for _, path := range paths {
		if path == "" {
			continue
		}
		abs, err := filepath.Abs(path)
		if err != nil {
			return nil, err
		}
		if !slices.Contains(out, abs) {
			out = append(out, abs)
		}
	}
	return out, nil
}

// EnvOptions builds a run's environment. The order is fixed: strip, Set, Sandbox
// (which may override OS roots), then SetAfter.
type EnvOptions struct {
	// Base is os.Environ() when nil.
	Base     []string
	Strip    *regexp.Regexp
	Set      map[string]string
	Sandbox  func(env map[string]string)
	SetAfter map[string]string
}

// IsolatedEnv returns the environment as sorted KEY=value entries. On Windows,
// where names ignore case, stripping and setting ignore it too.
func IsolatedEnv(o EnvOptions) []string {
	base := o.Base
	if base == nil {
		base = os.Environ()
	}
	windows := runtime.GOOS == "windows"
	env := map[string]string{}
	for _, entry := range base {
		key, value, _ := strings.Cut(entry, "=")
		if key == "" || (o.Strip != nil && (o.Strip.MatchString(key) || (windows && o.Strip.MatchString(strings.ToUpper(key))))) {
			continue
		}
		env[key] = value
	}
	put := func(values map[string]string) {
		for key, value := range values {
			if windows {
				for have := range env {
					if strings.EqualFold(have, key) {
						delete(env, have)
					}
				}
			}
			env[key] = value
		}
	}
	put(o.Set)
	if o.Sandbox != nil {
		o.Sandbox(env)
	}
	put(o.SetAfter)
	out := make([]string, 0, len(env))
	for key, value := range env {
		out = append(out, key+"="+value)
	}
	sort.Strings(out)
	return out
}

// StdinInput is the object read from standard input; Value is nil when there was none.
type StdinInput struct {
	Source string
	Value  map[string]any
}

// ReadStdinJSON reads one JSON object, waiting at most window for the end of the
// input. An empty or silent input gives no value; a partial one is an error.
func ReadStdinJSON(r io.Reader, window time.Duration) (StdinInput, error) {
	if f, ok := r.(*os.File); ok {
		if info, err := f.Stat(); err == nil && info.Mode()&os.ModeCharDevice != 0 {
			return StdinInput{Source: "defaults:tty"}, nil
		}
	}
	chunks := make(chan []byte)
	stop := make(chan struct{})
	defer close(stop)
	go func() {
		defer close(chunks)
		for {
			buf := make([]byte, 32*1024)
			n, err := r.Read(buf)
			if n > 0 {
				select {
				case chunks <- buf[:n]:
				case <-stop:
					return
				}
			}
			if err != nil {
				return
			}
		}
	}()
	timer := time.NewTimer(window)
	defer timer.Stop()
	var all []byte
	timedOut := false
read:
	for {
		select {
		case chunk, ok := <-chunks:
			if !ok {
				break read
			}
			all = append(all, chunk...)
		case <-timer.C:
			timedOut = true
			break read
		}
	}
	text := bytes.TrimSpace(all)
	if len(text) == 0 {
		if timedOut {
			return StdinInput{Source: "defaults:stdin-idle"}, nil
		}
		return StdinInput{Source: "defaults:stdin-empty"}, nil
	}
	if timedOut {
		return StdinInput{}, errors.New("stdin JSON did not finish within the read window")
	}
	var value any
	if err := json.Unmarshal(text, &value); err != nil {
		return StdinInput{}, fmt.Errorf("stdin is not valid JSON: %w", err)
	}
	object, ok := value.(map[string]any)
	if !ok {
		return StdinInput{}, errors.New("stdin JSON must be an object")
	}
	return StdinInput{Source: "stdin", Value: object}, nil
}

// Probe is what a HEAD request to a host showed.
type Probe struct {
	Reachable bool   `json:"reachable"`
	Code      string `json:"code,omitempty"`
	Status    int    `json:"status,omitempty"`
	Note      string `json:"note,omitempty"`
}

// The second number of each pair is Windows' socket error.
var networkErrnos = []struct {
	name   string
	errnos []syscall.Errno
}{
	{"ECONNREFUSED", []syscall.Errno{syscall.ECONNREFUSED, 10061}},
	{"ENETUNREACH", []syscall.Errno{syscall.ENETUNREACH, 10051}},
	{"EHOSTUNREACH", []syscall.Errno{syscall.EHOSTUNREACH, 10065}},
	{"ETIMEDOUT", []syscall.Errno{syscall.ETIMEDOUT, 10060}},
}

// probeFailure calls only network errors and timeouts unreachable, so that no
// other fault can pass a site problem off as a network one.
func probeFailure(err error) Probe {
	var dns *net.DNSError
	if errors.As(err, &dns) {
		switch {
		case dns.IsNotFound:
			return Probe{Code: "ENOTFOUND"}
		case dns.IsTimeout:
			return Probe{Code: "ETIMEDOUT"}
		case dns.IsTemporary:
			return Probe{Code: "EAI_AGAIN"}
		}
	}
	for _, known := range networkErrnos {
		for _, errno := range known.errnos {
			if errors.Is(err, errno) {
				return Probe{Code: known.name}
			}
		}
	}
	var network net.Error
	if errors.Is(err, context.DeadlineExceeded) || (errors.As(err, &network) && network.Timeout()) {
		return Probe{Code: "ETIMEDOUT"}
	}
	return Probe{Reachable: true, Note: "non-network error " + err.Error()}
}

// ProbeHost sends HEAD https://host/ and waits at most timeout (8s when zero).
// Any HTTP answer counts as reachable.
func ProbeHost(host string, timeout time.Duration) Probe {
	if timeout == 0 {
		timeout = 8 * time.Second
	}
	client := &http.Client{
		Timeout:       timeout,
		Transport:     &http.Transport{DisableKeepAlives: true},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	response, err := client.Head("https://" + host + "/")
	if err != nil {
		return probeFailure(err)
	}
	_ = response.Body.Close()
	return Probe{Reachable: true, Status: response.StatusCode}
}

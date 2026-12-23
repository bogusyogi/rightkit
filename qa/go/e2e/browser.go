//go:build unix

package e2e

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"testing"
	"time"
)

type Browser struct {
	t        testing.TB
	cmd      *exec.Cmd
	toChrome *os.File
	mu       sync.Mutex
	nextID   int
	pending  map[int]chan cdpReply
	events   chan cdpEvent
	profile  string
}

type cdpReply struct {
	Result json.RawMessage `json:"result"`
	Error  *struct {
		Code    int    `json:"code"`
		Message string `json:"message"`
	} `json:"error"`
}

type cdpEvent struct {
	Method    string          `json:"method"`
	SessionID string          `json:"sessionId"`
	Params    json.RawMessage `json:"params"`
}

func ChromePath() string {
	if path := os.Getenv(product.ChromeVariable); path != "" {
		return path
	}
	for _, pattern := range []string{"/opt/pw-browsers/chromium-*/chrome-linux*/chrome", "/opt/pw-browsers/chromium*/chrome-linux/chrome"} {
		if matches, _ := filepath.Glob(pattern); len(matches) > 0 {
			return matches[len(matches)-1]
		}
	}
	for _, name := range []string{"chromium", "chromium-browser", "google-chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"} {
		if path, err := exec.LookPath(name); err == nil {
			return path
		}
	}
	return ""
}

func LaunchBrowser(t testing.TB) *Browser {
	t.Helper()
	path := ChromePath()
	if path == "" {
		t.Skip("no Chromium found (set " + product.ChromeVariable + "), so the web client cannot be driven")
	}
	profile, err := os.MkdirTemp("", product.TempPrefix+"chrome-")
	if err != nil {
		t.Fatal(err)
	}
	commandsRead, commandsWrite, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	repliesRead, repliesWrite, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	args := []string{"--headless=new", "--remote-debugging-pipe", "--user-data-dir=" + profile,
		"--no-first-run", "--no-default-browser-check", "--disable-gpu", "about:blank"}
	if os.Geteuid() == 0 {
		args = append([]string{"--no-sandbox"}, args...)
	}
	cmd := exec.Command(path, args...)
	cmd.ExtraFiles = []*os.File{commandsRead, repliesWrite}
	if err := cmd.Start(); err != nil {
		t.Fatalf("start Chromium: %v", err)
	}
	commandsRead.Close()
	repliesWrite.Close()
	b := &Browser{t: t, cmd: cmd, toChrome: commandsWrite, pending: map[int]chan cdpReply{}, events: make(chan cdpEvent, 1024), profile: profile}
	go b.read(repliesRead)
	t.Cleanup(b.Close)
	return b
}

func (b *Browser) read(from *os.File) {
	reader := bufio.NewReader(from)
	for {
		frame, err := reader.ReadBytes(0)
		if err != nil {
			return
		}
		frame = frame[:len(frame)-1]
		var envelope struct {
			ID int `json:"id"`
			cdpReply
			cdpEvent
		}
		if json.Unmarshal(frame, &envelope) != nil {
			continue
		}
		if envelope.ID != 0 {
			b.mu.Lock()
			reply := b.pending[envelope.ID]
			delete(b.pending, envelope.ID)
			b.mu.Unlock()
			if reply != nil {
				reply <- envelope.cdpReply
			}
			continue
		}
		select {
		case b.events <- envelope.cdpEvent:
		default:
		}
	}
}

func (b *Browser) Call(session, method string, params any, into any) error {
	b.mu.Lock()
	b.nextID++
	id := b.nextID
	reply := make(chan cdpReply, 1)
	b.pending[id] = reply
	b.mu.Unlock()
	message := map[string]any{"id": id, "method": method}
	if params != nil {
		message["params"] = params
	}
	if session != "" {
		message["sessionId"] = session
	}
	encoded, _ := json.Marshal(message)
	if _, err := b.toChrome.Write(append(encoded, 0)); err != nil {
		return err
	}
	select {
	case answer := <-reply:
		if answer.Error != nil {
			return fmt.Errorf("%s: %s", method, answer.Error.Message)
		}
		if into != nil && len(answer.Result) > 0 {
			return json.Unmarshal(answer.Result, into)
		}
		return nil
	case <-time.After(60 * time.Second):
		return fmt.Errorf("%s: no reply from Chromium within 60 s", method)
	}
}

func (b *Browser) Close() {
	if b.cmd.Process != nil {
		b.Call("", "Browser.close", nil, nil)
		done := make(chan struct{})
		go func() { b.cmd.Wait(); close(done) }()
		select {
		case <-done:
		case <-time.After(5 * time.Second):
			b.cmd.Process.Kill()
		}
	}
	b.toChrome.Close()
	os.RemoveAll(b.profile)
}

type Page struct {
	b       *Browser
	session string
}

func (b *Browser) NewPage(headers map[string]string) *Page {
	b.t.Helper()
	var target struct {
		TargetID string `json:"targetId"`
	}
	if err := b.Call("", "Target.createTarget", map[string]any{"url": "about:blank"}, &target); err != nil {
		b.t.Fatal(err)
	}
	var attached struct {
		SessionID string `json:"sessionId"`
	}
	if err := b.Call("", "Target.attachToTarget", map[string]any{"targetId": target.TargetID, "flatten": true}, &attached); err != nil {
		b.t.Fatal(err)
	}
	page := &Page{b: b, session: attached.SessionID}
	for _, method := range []string{"Page.enable", "Runtime.enable", "Network.enable"} {
		if err := b.Call(page.session, method, nil, nil); err != nil {
			b.t.Fatal(err)
		}
	}
	if len(headers) > 0 {
		if err := b.Call(page.session, "Network.setExtraHTTPHeaders", map[string]any{"headers": headers}, nil); err != nil {
			b.t.Fatal(err)
		}
	}
	return page
}

func (p *Page) waitLoad(d time.Duration) error {
	deadline := time.After(d)
	for {
		select {
		case event := <-p.b.events:
			if event.SessionID == p.session && event.Method == "Page.loadEventFired" {
				return nil
			}
		case <-deadline:
			return errors.New("the page did not finish loading")
		}
	}
}

func (p *Page) Goto(url string) {
	p.b.t.Helper()
	var navigated struct {
		ErrorText string `json:"errorText"`
	}
	if err := p.b.Call(p.session, "Page.navigate", map[string]any{"url": url}, &navigated); err != nil {
		p.b.t.Fatal(err)
	}
	if navigated.ErrorText != "" {
		p.b.t.Fatalf("navigate %s: %s", url, navigated.ErrorText)
	}
	if err := p.waitLoad(30 * time.Second); err != nil {
		p.b.t.Fatalf("navigate %s: %v", url, err)
	}
}

func (p *Page) Reload() {
	p.b.t.Helper()
	if err := p.b.Call(p.session, "Page.reload", map[string]any{}, nil); err != nil {
		p.b.t.Fatal(err)
	}
	if err := p.waitLoad(30 * time.Second); err != nil {
		p.b.t.Fatalf("reload: %v", err)
	}
}

func (p *Page) Evaluate(expression string) (any, error) {
	var evaluated struct {
		Result struct {
			Value any `json:"value"`
		} `json:"result"`
		ExceptionDetails *struct {
			Text string `json:"text"`
		} `json:"exceptionDetails"`
	}
	err := p.b.Call(p.session, "Runtime.evaluate", map[string]any{"expression": expression, "returnByValue": true, "awaitPromise": true}, &evaluated)
	if err != nil {
		return nil, err
	}
	if evaluated.ExceptionDetails != nil {
		return nil, fmt.Errorf("evaluate: %s", evaluated.ExceptionDetails.Text)
	}
	return evaluated.Result.Value, nil
}

func (p *Page) EvaluateString(expression string) string {
	value, err := p.Evaluate(expression)
	if err != nil {
		return ""
	}
	text, _ := value.(string)
	return text
}

func (p *Page) URL() string {
	return p.EvaluateString("location.href")
}

func (p *Page) Close() {
	p.b.Call(p.session, "Page.close", nil, nil)
}

//go:build windows || linux || darwin

package installed

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strings"
	"testing"
	"time"
)

type request struct {
	Type   string `json:"type"`
	ID     uint64 `json:"id"`
	Method string `json:"method"`
}

func pipes(t *testing.T) (*Client, *io.PipeWriter, *bufio.Scanner) {
	t.Helper()
	fromEngine, engineOut := io.Pipe()
	engineIn, toEngine := io.Pipe()
	t.Cleanup(func() {
		_ = engineOut.Close()
		_ = engineIn.Close()
	})
	return NewClient(fromEngine, toEngine), engineOut, bufio.NewScanner(engineIn)
}

func next(t *testing.T, in *bufio.Scanner) request {
	t.Helper()
	var r request
	if !in.Scan() {
		t.Fatal("no request", in.Err())
	}
	if err := json.Unmarshal(in.Bytes(), &r); err != nil || r.Type != "request" {
		t.Fatal(in.Text(), err)
	}
	return r
}

type answer struct {
	method string
	result json.RawMessage
	err    error
}

func call(ctx context.Context, c *Client, method string, out chan<- answer) {
	go func() {
		result, err := c.Call(ctx, method, nil)
		out <- answer{method, result, err}
	}()
}

func limited(t *testing.T) context.Context {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	t.Cleanup(cancel)
	return ctx
}

func TestClientFramesAndOrder(t *testing.T) {
	c, out, in := pipes(t)
	ctx := limited(t)
	send := func(line string) {
		if _, err := fmt.Fprintln(out, line); err != nil {
			t.Error(err)
		}
	}
	answers := make(chan answer, 2)
	go send(`{"type":"hello","engine":"e","version":"1","contract_version":1}`)
	hello, err := c.Hello(ctx)
	if err != nil || hello.Engine != "e" || hello.ContractVersion != 1 {
		t.Fatal(hello, err)
	}
	call(ctx, c, "first", answers)
	first := next(t, in)
	call(ctx, c, "second", answers)
	second := next(t, in)
	if first.ID == second.ID {
		t.Fatal("ids repeat")
	}
	send(`not json`)
	send(`{"type":"event","event":{"event":"a"}}`)
	send(fmt.Sprintf(`{"type":"event","id":%d,"event":{"event":"b"}}`, first.ID))
	send(fmt.Sprintf(`{"type":"response","id":%d,"ok":false,"error":{"code":"x","message":"y"}}`, second.ID))
	send(fmt.Sprintf(`{"type":"response","id":%d,"ok":true,"result":1}`, first.ID))
	send(`{"type":"bye","reason":"done"}`)
	for range 2 {
		got := <-answers
		if got.method == "first" {
			if got.err != nil || string(got.result) != "1" {
				t.Fatal(got)
			}
			continue
		}
		var wire *WireError
		if !errors.As(got.err, &wire) || wire.Error() != "x: y" {
			t.Fatal(got.err)
		}
	}
	if reason, err := c.Bye(ctx); err != nil || reason != "done" {
		t.Fatal(reason, err)
	}
	event, err := c.WaitEvent(func(e Event) bool { return e.Name == "b" }, time.Second)
	if err != nil || event.ID == nil || *event.ID != first.ID {
		t.Fatal(event, err)
	}
	if events := c.Events(); len(events) != 2 || events[0].Name != "a" {
		t.Fatal(events)
	}
	if bad := c.Unreadable(); len(bad) != 1 || bad[0].Line != "not json" {
		t.Fatal(bad)
	}
}

func TestClientLateAnswer(t *testing.T) {
	c, out, in := pipes(t)
	short, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	answers := make(chan answer, 1)
	call(short, c, "slow", answers)
	slow := next(t, in)
	if got := <-answers; !errors.Is(got.err, context.DeadlineExceeded) {
		t.Fatal(got.err)
	}
	call(limited(t), c, "quick", answers)
	quick := next(t, in)
	for _, id := range []uint64{slow.ID, quick.ID} {
		if _, err := fmt.Fprintf(out, "{\"type\":\"response\",\"id\":%d,\"ok\":true,\"result\":%d}\n", id, id); err != nil {
			t.Fatal(err)
		}
	}
	if got := <-answers; got.err != nil || string(got.result) != fmt.Sprint(quick.ID) {
		t.Fatal(got)
	}
	if bad := c.Unreadable(); len(bad) != 0 {
		t.Fatal("a late answer was called unreadable:", bad)
	}
}

// heldWriter keeps each write waiting until released, as a full pipe does.
type heldWriter struct {
	entered chan string
	release chan struct{}
}

func (w heldWriter) Write(p []byte) (int, error) {
	w.entered <- string(p)
	<-w.release
	return len(p), nil
}

func TestClientDoesNotSendAfterTheLimit(t *testing.T) {
	fromEngine, engineOut := io.Pipe()
	w := heldWriter{entered: make(chan string, 2), release: make(chan struct{})}
	t.Cleanup(func() {
		close(w.release)
		_ = engineOut.Close()
	})
	c := NewClient(fromEngine, w)
	call(limited(t), c, "first", make(chan answer, 1))
	<-w.entered
	short, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if _, err := c.Call(short, "second", nil); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatal(err)
	}
	w.release <- struct{}{}
	select {
	case line := <-w.entered:
		t.Fatal("sent after its limit:", line)
	case <-time.After(200 * time.Millisecond):
	}
}

func TestClientFrameLimit(t *testing.T) {
	c, out, _ := pipes(t)
	go func() {
		pad := strings.Repeat("x", frameLimit)
		_, _ = fmt.Fprintf(out, "{\"type\":\"event\",\"event\":{\"event\":\"big\",\"pad\":\"%s\"}}\n", pad)
		_, _ = fmt.Fprintln(out, `{"type":"event","event":{"event":"after"}}`)
	}()
	if _, err := c.WaitEvent(func(e Event) bool { return e.Name == "after" }, 10*time.Second); err != nil {
		t.Fatal(err)
	}
	if events, bad := c.Events(), c.Unreadable(); len(events) != 1 || len(bad) != 1 || bad[0].Reason != "line over the frame limit" {
		t.Fatal(len(events), len(bad))
	}
}

func TestClientClosedErrorHidesTheOutput(t *testing.T) {
	c, out, _ := pipes(t)
	if _, err := fmt.Fprintln(out, "token=hunter2"); err != nil {
		t.Fatal(err)
	}
	if err := out.Close(); err != nil {
		t.Fatal(err)
	}
	_, err := c.Hello(limited(t))
	if !errors.Is(err, ErrClosed) || strings.Contains(err.Error(), "hunter2") {
		t.Fatal(err)
	}
	if bad := c.Unreadable(); len(bad) != 1 || bad[0].Line != "token=hunter2" {
		t.Fatal(bad)
	}
}

func TestClientChildCloses(t *testing.T) {
	c, out, in := pipes(t)
	ctx := limited(t)
	answers := make(chan answer, 1)
	call(ctx, c, "waiting", answers)
	next(t, in)
	if err := out.Close(); err != nil {
		t.Fatal(err)
	}
	if got := <-answers; !errors.Is(got.err, ErrClosed) {
		t.Fatal(got.err)
	}
	if _, err := c.Call(ctx, "late", nil); !errors.Is(err, ErrClosed) {
		t.Fatal(err)
	}
	if _, err := c.WaitEvent(func(Event) bool { return true }, time.Second); !errors.Is(err, ErrClosed) {
		t.Fatal(err)
	}
}

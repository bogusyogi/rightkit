//go:build windows || linux || darwin

package installed

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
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

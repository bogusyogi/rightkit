//go:build windows || linux || darwin

package installed

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"slices"
	"sync"
	"time"
)

// frameLimit is the longest line either side of the sidecar wire sends.
const frameLimit = 16 * 1024 * 1024

// ErrClosed is returned once the child's output has ended.
var ErrClosed = errors.New("engine closed")

// Hello is the engine's first frame.
type Hello struct {
	Engine          string
	Version         string
	ContractVersion uint32
}

// Event is an event frame. ID is the request it reports on, nil when
// unsolicited. Name is the payload's "event" field, if it has one.
type Event struct {
	ID        *uint64         `json:"id,omitempty"`
	SessionID string          `json:"session_id,omitempty"`
	Name      string          `json:"name,omitempty"`
	Payload   json.RawMessage `json:"event"`
}

// WireError is the error of a failed response.
type WireError struct {
	Code      string          `json:"code"`
	Message   string          `json:"message"`
	Retryable bool            `json:"retryable"`
	Details   json.RawMessage `json:"details,omitempty"`
}

func (e *WireError) Error() string { return e.Code + ": " + e.Message }

// BadLine is a line of the child's output that was not a usable frame.
type BadLine struct {
	Line   string `json:"line"`
	Reason string `json:"reason"`
}

type reply struct {
	result json.RawMessage
	err    error
}

// Client speaks the sidecar wire: one JSON frame per line.
type Client struct {
	out   io.Writer
	write sync.Mutex

	mu        sync.Mutex
	nextID    uint64
	pending   map[uint64]chan reply
	abandoned map[uint64]bool
	events    []Event
	hello     *Hello
	bye       *string
	bad       []BadLine
	badCount  int
	closed    error
	changed   chan struct{}
}

// NewClient reads the child's output from in and writes requests to out.
func NewClient(in io.Reader, out io.Writer) *Client {
	c := &Client{out: out, pending: map[uint64]chan reply{}, abandoned: map[uint64]bool{}, changed: make(chan struct{})}
	go c.read(in)
	return c
}

func (c *Client) read(in io.Reader) {
	reader := bufio.NewReaderSize(in, 64*1024)
	var line []byte
	tooLong := false
	for {
		part, err := reader.ReadSlice('\n')
		if len(line)+len(part) > frameLimit {
			tooLong = true
		}
		if !tooLong {
			line = append(line, part...)
		}
		if errors.Is(err, bufio.ErrBufferFull) {
			continue
		}
		c.mu.Lock()
		if tooLong {
			c.keep(line, "line over the frame limit")
		} else if len(bytes.TrimSpace(line)) > 0 {
			c.take(bytes.TrimSpace(line))
		}
		if err != nil {
			c.end(err)
		}
		close(c.changed)
		c.changed = make(chan struct{})
		c.mu.Unlock()
		if err != nil {
			return
		}
		line, tooLong = line[:0], false
	}
}

// keep records an unusable line; c.mu is held. The first 100 are kept.
func (c *Client) keep(line []byte, reason string) {
	c.badCount++
	if len(c.bad) < 100 {
		c.bad = append(c.bad, BadLine{Line: string(line[:min(len(line), 2000)]), Reason: reason})
	}
}

// take handles one frame; c.mu is held.
func (c *Client) take(line []byte) {
	var f struct {
		Type            string          `json:"type"`
		ID              *uint64         `json:"id"`
		OK              *bool           `json:"ok"`
		Result          json.RawMessage `json:"result"`
		Error           *WireError      `json:"error"`
		Event           json.RawMessage `json:"event"`
		SessionID       string          `json:"session_id"`
		Engine          string          `json:"engine"`
		Version         string          `json:"version"`
		ContractVersion uint32          `json:"contract_version"`
		Reason          string          `json:"reason"`
	}
	if err := json.Unmarshal(line, &f); err != nil {
		c.keep(line, err.Error())
		return
	}
	switch f.Type {
	case "hello":
		c.hello = &Hello{Engine: f.Engine, Version: f.Version, ContractVersion: f.ContractVersion}
	case "ready":
	case "event":
		if f.Event == nil {
			c.keep(line, "event frame without event")
			return
		}
		var named struct {
			Event string `json:"event"`
		}
		_ = json.Unmarshal(f.Event, &named) // a payload need not name itself
		c.events = append(c.events, Event{ID: f.ID, SessionID: f.SessionID, Name: named.Event, Payload: f.Event})
	case "response":
		if f.ID == nil {
			c.keep(line, "response without id")
			return
		}
		waiter, ok := c.pending[*f.ID]
		if !ok {
			if !c.abandoned[*f.ID] {
				c.keep(line, "response to no open request")
			}
			delete(c.abandoned, *f.ID)
			return
		}
		delete(c.pending, *f.ID)
		switch {
		case f.OK == nil:
			c.keep(line, "response without ok")
			waiter <- reply{err: errors.New("response without ok")}
		case *f.OK:
			waiter <- reply{result: f.Result}
		case f.Error == nil:
			c.keep(line, "failed response without error")
			waiter <- reply{err: errors.New("failed response without error")}
		default:
			waiter <- reply{err: f.Error}
		}
	case "bye":
		c.bye = &f.Reason
	default:
		c.keep(line, "unknown frame type")
	}
}

// end fails every open request; c.mu is held.
func (c *Client) end(cause error) {
	detail := "end of output"
	if cause != io.EOF {
		detail = cause.Error()
	}
	// Never the lines themselves: they may hold paths or tokens.
	if n := len(c.bad); n > 0 {
		detail += fmt.Sprintf("; %d unreadable lines, see Unreadable; the last kept: %s", c.badCount, c.bad[n-1].Reason)
	}
	c.closed = fmt.Errorf("%w (%s)", ErrClosed, detail)
	for id, waiter := range c.pending {
		delete(c.pending, id)
		waiter <- reply{err: c.closed}
	}
}

func (c *Client) drop(id uint64) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if _, ok := c.pending[id]; ok {
		delete(c.pending, id)
		c.abandoned[id] = true
	}
}

// Call sends one request and waits for its response or the end of ctx. A failed
// response is a *WireError.
func (c *Client) Call(ctx context.Context, method string, params any) (json.RawMessage, error) {
	c.mu.Lock()
	if c.closed != nil {
		c.mu.Unlock()
		return nil, c.closed
	}
	c.nextID++
	id := c.nextID
	waiter := make(chan reply, 1)
	c.pending[id] = waiter
	c.mu.Unlock()

	line, err := requestLine(id, method, params)
	if err != nil {
		c.drop(id)
		return nil, err
	}
	written := c.post(ctx, line)
	for {
		select {
		case r := <-waiter:
			return r.result, r.err
		case err := <-written:
			if err != nil {
				c.drop(id)
				if ctx.Err() != nil {
					return nil, fmt.Errorf("waiting for the response to %s: %w", method, ctx.Err())
				}
				return nil, fmt.Errorf("%w: writing %s: %v", ErrClosed, method, err)
			}
			written = nil
		case <-ctx.Done():
			c.drop(id)
			return nil, fmt.Errorf("waiting for the response to %s: %w", method, ctx.Err())
		}
	}
}

// Send writes one request without waiting for its response, which is dropped. It
// writes even after the engine's output has ended.
func (c *Client) Send(ctx context.Context, method string, params any) error {
	c.mu.Lock()
	c.nextID++
	id := c.nextID
	c.abandoned[id] = true
	c.mu.Unlock()
	line, err := requestLine(id, method, params)
	if err != nil {
		return err
	}
	select {
	case err := <-c.post(ctx, line):
		return err
	case <-ctx.Done():
		return fmt.Errorf("sending %s: %w", method, ctx.Err())
	}
}

func requestLine(id uint64, method string, params any) ([]byte, error) {
	line, err := json.Marshal(struct {
		Type   string `json:"type"`
		ID     uint64 `json:"id"`
		Method string `json:"method"`
		Params any    `json:"params,omitempty"`
	}{"request", id, method, params})
	return append(line, '\n'), err
}

// post writes line in the background and reports how that went. A line whose ctx
// ended while another write held the pipe is not sent.
func (c *Client) post(ctx context.Context, line []byte) <-chan error {
	written := make(chan error, 1)
	go func() {
		c.write.Lock()
		defer c.write.Unlock()
		if err := ctx.Err(); err != nil {
			written <- err
			return
		}
		_, err := c.out.Write(line)
		written <- err
	}()
	return written
}

// await returns when ready, run under the lock, is true.
func (c *Client) await(ctx context.Context, what string, ready func() bool) error {
	for {
		c.mu.Lock()
		ok, closed, changed := ready(), c.closed, c.changed
		c.mu.Unlock()
		switch {
		case ok:
			return nil
		case closed != nil:
			return fmt.Errorf("waiting for %s: %w", what, closed)
		}
		select {
		case <-changed:
		case <-ctx.Done():
			return fmt.Errorf("waiting for %s: %w", what, ctx.Err())
		}
	}
}

// Hello waits for the hello frame.
func (c *Client) Hello(ctx context.Context) (Hello, error) {
	var hello Hello
	err := c.await(ctx, "hello", func() bool {
		if c.hello != nil {
			hello = *c.hello
		}
		return c.hello != nil
	})
	return hello, err
}

// Bye waits for the bye frame and returns its reason.
func (c *Client) Bye(ctx context.Context) (string, error) {
	var reason string
	err := c.await(ctx, "bye", func() bool {
		if c.bye != nil {
			reason = *c.bye
		}
		return c.bye != nil
	})
	return reason, err
}

// WaitEvent returns the first event, past ones included, that match accepts,
// waiting at most limit.
func (c *Client) WaitEvent(match func(Event) bool, limit time.Duration) (Event, error) {
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	seen := 0
	for {
		var fresh []Event
		err := c.await(ctx, "an event", func() bool {
			fresh = slices.Clone(c.events[seen:])
			return len(fresh) > 0
		})
		if err != nil {
			return Event{}, err
		}
		seen += len(fresh)
		for _, event := range fresh {
			if match(event) {
				return event, nil
			}
		}
		if err := ctx.Err(); err != nil {
			return Event{}, fmt.Errorf("waiting for an event: %w", err)
		}
	}
}

// Events lists every event so far, in order.
func (c *Client) Events() []Event {
	c.mu.Lock()
	defer c.mu.Unlock()
	return slices.Clone(c.events)
}

// Unreadable lists the lines that were not usable frames.
func (c *Client) Unreadable() []BadLine {
	c.mu.Lock()
	defer c.mu.Unlock()
	return slices.Clone(c.bad)
}

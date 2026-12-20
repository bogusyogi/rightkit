// Package daemon is a Go client of the rightkit-daemon local protocol, ported from
// crates/rightkit-daemon (client.rs, transport.rs, record.rs, error.rs). Only what the owner
// door of rightkit-qa needs is ported: discovery through service.json, the hello handshake and
// lock-step request/response calls with event frames, the per-request deadline and abort.
//
// Wire protocol: one JSON object per line (UTF-8, terminated by "\n", at most FrameLimit bytes
// before the terminator).
//
//	client -> {"type":"hello","app":<app>,"protocol_major":1}
//	host   -> {"ok":true,...hello fields...}  or  {"ok":false,"error":{code,message,retryable}}
//	client -> {"type":"request","id":<n>,"method":<m>,"params":<json>}
//	host   -> {"type":"event","id":<n>,"event":<json>}*  then
//	          {"type":"response","id":<n>,"ok":true,"result":<json>}  or
//	          {"type":"response","id":<n>,"ok":false,"error":{code,message,retryable,details?}}
//
// Frames whose id is not the awaited one are skipped. One request is in flight per connection.
package daemon

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"sync/atomic"
	"time"
)

// ProtocolMajor is the only protocol major this client speaks (record.rs PROTOCOL_MAJOR).
const ProtocolMajor = 1

// FrameLimit is the largest frame payload in bytes (client.rs LIMIT, 16 MiB).
const FrameLimit = 16 * 1024 * 1024

// DefaultDeadline is the default per-request deadline (client.rs DEFAULT_DEADLINE).
const DefaultDeadline = 120 * time.Second

// Error codes (error.rs).
const (
	ErrorHostHandoff      = "host_handoff"
	ErrorHostIdentity     = "host_identity"
	ErrorSuiteUnresolved  = "suite_unresolved"
	ErrorNotAllowed       = "request_not_allowed"
	ErrorResponseTooLarge = "response_too_large"
	ErrorRequestTooLarge  = "request_too_large"
	ErrorBadChunk         = "bad_chunk"
	ErrorConnectionClosed = "connection_closed"
	ErrorTimeout          = "request_timeout"
	ErrorUnavailable      = "service_unavailable"
	ErrorUnauthenticated  = "unauthenticated"
	ErrorForbidden        = "forbidden"
	ErrorRevisionConflict = "revision_conflict"
	ErrorRateLimited      = "rate_limited"
	errorProtocolMismatch = "protocol_mismatch"
	errorIO               = "io"
	errorDefaultWireCode  = "error"
	helloType             = "hello"
	requestType           = "request"
)

// ServiceError is the typed wire error. Retryable means resubmitting the request can succeed.
// Its text is "<code>: <message>", as ServiceError's Display in Rust.
type ServiceError struct {
	Code      string
	Message   string
	Retryable bool
	// Details is the optional structured data of the error; nil when absent or null.
	Details json.RawMessage
}

// Error implements error.
func (e *ServiceError) Error() string { return e.Code + ": " + e.Message }

// NewServiceError is ServiceError::new (not retryable).
func NewServiceError(code, message string) *ServiceError {
	return &ServiceError{Code: code, Message: message}
}

// NewRetryableError is ServiceError::retryable.
func NewRetryableError(code, message string) *ServiceError {
	return &ServiceError{Code: code, Message: message, Retryable: true}
}

// ServiceErrorFromJSON is ServiceError::from_value: code defaults to "error", message to "",
// retryable to false; details is kept only when present and not null. A value that is not an
// object reads as all defaults.
func ServiceErrorFromJSON(raw json.RawMessage) *ServiceError {
	var m map[string]any
	if len(raw) > 0 {
		if json.Unmarshal(raw, &m) != nil {
			m = nil
		}
	}
	return serviceErrorFromMap(m)
}

func serviceErrorFromMap(m map[string]any) *ServiceError {
	e := &ServiceError{Code: errorDefaultWireCode}
	if s, ok := m["code"].(string); ok {
		e.Code = s
	}
	if s, ok := m["message"].(string); ok {
		e.Message = s
	}
	if b, ok := m["retryable"].(bool); ok {
		e.Retryable = b
	}
	if d, present := m["details"]; present && d != nil {
		if b, err := json.Marshal(d); err == nil {
			e.Details = b
		}
	}
	return e
}

func closedError() *ServiceError {
	return NewRetryableError(ErrorConnectionClosed, "connection closed before a response arrived")
}

func timedOut(what string, d time.Duration) *ServiceError {
	return NewServiceError(ErrorTimeout, fmt.Sprintf("%s exceeded the %d ms deadline; connection aborted", what, d.Milliseconds()))
}

// Conn is an established duplex byte stream to a host. Shutdown aborts it from any goroutine:
// a blocked Read or Write returns and the host sees a disconnect.
type Conn struct {
	Reader   io.Reader
	Writer   io.Writer
	Shutdown func()
}

// Dialer opens a Conn to an endpoint (a Unix socket path or a Windows named-pipe name).
type Dialer func(endpoint string) (*Conn, error)

// Client is a connection to one host of a service. One request is in flight at a time.
type Client struct {
	br         *bufio.Reader
	w          io.Writer
	lock       chan struct{}
	nextID     atomic.Uint64
	dead       atomic.Bool
	hello      json.RawMessage
	record     ServiceRecord
	shutdown   func()
	deadlineMS atomic.Uint64
}

// ConnectOptions says how to find and call one service.
type ConnectOptions struct {
	Suite   Suite
	Service string
	App     string
	// Deadline bounds connect + hello and becomes the per-request deadline; 0 = unbounded.
	Deadline time.Duration
	// Dial opens the transport; nil uses the OS transport (Dial).
	Dial Dialer
}

// Connect discovers the live host of service on suite and says hello as app, bounded by
// DefaultDeadline. The host is not authenticated beyond the transport's same-user check.
func Connect(suite Suite, service, app string) (*Client, error) {
	return ConnectWith(ConnectOptions{Suite: suite, Service: service, App: app, Deadline: DefaultDeadline})
}

// ConnectWith is Connect with explicit options (Client::connect_with and connect_bounded).
// The returned error is a *ServiceError.
func ConnectWith(o ConnectOptions) (*Client, error) {
	if o.Deadline <= 0 {
		return handshake(o)
	}
	type result struct {
		c   *Client
		err error
	}
	ch := make(chan result, 1)
	go func() {
		c, err := handshake(o)
		ch <- result{c, err}
	}()
	t := time.NewTimer(o.Deadline + 250*time.Millisecond)
	defer t.Stop()
	select {
	case r := <-ch:
		return r.c, r.err
	case <-t.C:
		// A client that arrives after the deadline is closed.
		go func() {
			if r := <-ch; r.c != nil {
				r.c.Abort()
			}
		}()
		return nil, timedOut("connect", o.Deadline)
	}
}

func handshake(o ConnectOptions) (*Client, error) {
	record, err := ReadRecord(o.Suite, o.Service)
	if err != nil {
		return nil, NewRetryableError(ErrorUnavailable,
			fmt.Sprintf("could not read service.json for %s (try again): %v", o.Service, err))
	}
	if record == nil {
		return nil, NewRetryableError(ErrorUnavailable, "no service.json for "+o.Service)
	}
	if record.ProtocolMajor != ProtocolMajor {
		return nil, NewServiceError(errorProtocolMismatch, fmt.Sprintf("host speaks protocol %d", record.ProtocolMajor))
	}
	dial := o.Dial
	if dial == nil {
		dial = Dial
	}
	conn, err := dial(record.Endpoint)
	if err != nil {
		return nil, NewRetryableError(ErrorUnavailable, fmt.Sprintf("%s host unreachable: %v", o.Service, err))
	}
	return NewClient(conn, *record, o.App, o.Deadline)
}

// NewClient says hello on an established Conn and returns the Client. It is the seam a fake
// in-memory transport uses. deadline bounds the hello and becomes the per-request deadline
// (0 = unbounded). The returned error is a *ServiceError.
func NewClient(conn *Conn, record ServiceRecord, app string, deadline time.Duration) (*Client, error) {
	c := &Client{
		br:       bufio.NewReader(conn.Reader),
		w:        conn.Writer,
		lock:     make(chan struct{}, 1),
		record:   record,
		shutdown: conn.Shutdown,
	}
	if c.shutdown == nil {
		c.shutdown = func() {}
	}
	c.nextID.Store(1)
	var fired atomic.Bool
	var wd *time.Timer
	if deadline > 0 {
		wd = time.AfterFunc(deadline, func() {
			fired.Store(true)
			c.shutdown()
		})
	}
	hello, herr := c.sayHello(app)
	if wd != nil {
		wd.Stop()
	}
	if herr != nil {
		timedOutFlag := fired.Load()
		c.shutdown()
		if timedOutFlag {
			return nil, timedOut("hello", deadline)
		}
		return nil, herr
	}
	var m map[string]any
	_ = json.Unmarshal(hello, &m)
	if m["ok"] != true {
		var e any
		if m != nil {
			e = m["error"]
		}
		c.shutdown()
		if em, ok := e.(map[string]any); ok {
			return nil, serviceErrorFromMap(em)
		}
		return nil, serviceErrorFromMap(nil)
	}
	c.hello = hello
	if deadline > 0 {
		c.deadlineMS.Store(uint64(deadline.Milliseconds()))
	}
	return c, nil
}

func (c *Client) sayHello(app string) (json.RawMessage, *ServiceError) {
	frame, err := EncodeFrame(map[string]any{"type": helloType, "app": app, "protocol_major": ProtocolMajor}, FrameLimit)
	if err != nil {
		return nil, NewServiceError(errorIO, err.Error())
	}
	if _, err := c.w.Write(frame); err != nil {
		return nil, NewServiceError(errorIO, err.Error())
	}
	line, err := ReadFrame(c.br, FrameLimit)
	if err != nil {
		if errors.Is(err, io.EOF) {
			return nil, closedError()
		}
		return nil, NewServiceError(errorIO, err.Error())
	}
	if !json.Valid(line) {
		return nil, NewServiceError(errorIO, "the hello reply is not JSON")
	}
	return json.RawMessage(line), nil
}

// Record is the discovery record the client connected through.
func (c *Client) Record() ServiceRecord { return c.record }

// Hello is the host's hello reply.
func (c *Client) Hello() json.RawMessage { return c.hello }

// SetDeadline sets the per-request deadline for later calls (0 = unbounded).
func (c *Client) SetDeadline(d time.Duration) {
	if d <= 0 {
		c.deadlineMS.Store(0)
		return
	}
	ms := uint64(d.Milliseconds())
	if ms < 1 {
		ms = 1
	}
	c.deadlineMS.Store(ms)
}

// Abort closes the connection from any goroutine. A request blocked in Call returns
// connection_closed.
func (c *Client) Abort() {
	c.dead.Store(true)
	c.shutdown()
}

// Close is Abort.
func (c *Client) Close() { c.Abort() }

// IsClosed reports whether the connection is known closed.
func (c *Client) IsClosed() bool { return c.dead.Load() }

// Call sends one request and returns its result. The error is a *ServiceError.
func (c *Client) Call(method string, params any) (json.RawMessage, error) {
	return c.CallEvents(method, params, nil)
}

// CallEvents is Call streaming the request's event frames to onEvent (nil ignores them).
func (c *Client) CallEvents(method string, params any, onEvent func(json.RawMessage)) (json.RawMessage, error) {
	var deadline time.Time
	if ms := c.deadlineMS.Load(); ms != 0 {
		deadline = time.Now().Add(time.Duration(ms) * time.Millisecond)
	}
	raw, serr := c.callUntil(method, params, deadline, onEvent)
	if serr != nil {
		return nil, serr
	}
	return raw, nil
}

type inFrame struct {
	Type   string          `json:"type"`
	ID     *uint64         `json:"id"`
	OK     any             `json:"ok"`
	Event  json.RawMessage `json:"event"`
	Result json.RawMessage `json:"result"`
	Error  json.RawMessage `json:"error"`
}

func (c *Client) acquire(deadline time.Time) bool {
	if deadline.IsZero() {
		c.lock <- struct{}{}
		return true
	}
	left := time.Until(deadline)
	if left <= 0 {
		select {
		case c.lock <- struct{}{}:
			return true
		default:
			return false
		}
	}
	t := time.NewTimer(left)
	defer t.Stop()
	select {
	case c.lock <- struct{}{}:
		return true
	case <-t.C:
		return false
	}
}

func (c *Client) callUntil(method string, params any, deadline time.Time, onEvent func(json.RawMessage)) (json.RawMessage, *ServiceError) {
	var total time.Duration
	if !deadline.IsZero() {
		total = time.Until(deadline).Round(time.Millisecond)
		if total < 0 {
			total = 0
		}
	}
	if c.dead.Load() {
		return nil, closedError()
	}
	id := c.nextID.Add(1) - 1
	if !c.acquire(deadline) {
		return nil, timedOut(fmt.Sprintf("request `%s` waiting for the connection", method), total)
	}
	defer func() { <-c.lock }()
	if c.dead.Load() {
		return nil, closedError()
	}
	var fired atomic.Bool
	if !deadline.IsZero() {
		left := time.Until(deadline)
		if left < 0 {
			left = 0
		}
		wd := time.AfterFunc(left, func() {
			fired.Store(true)
			c.shutdown()
		})
		defer wd.Stop()
	}
	result, serr := c.exchange(id, method, params, onEvent)
	if fired.Load() && serr != nil {
		c.dead.Store(true)
		return nil, timedOut(fmt.Sprintf("request `%s`", method), total)
	}
	if serr != nil && serr.Code == ErrorConnectionClosed {
		c.dead.Store(true)
	}
	return result, serr
}

func (c *Client) exchange(id uint64, method string, params any, onEvent func(json.RawMessage)) (json.RawMessage, *ServiceError) {
	frame, err := EncodeFrame(map[string]any{"type": requestType, "id": id, "method": method, "params": params}, FrameLimit)
	if err != nil {
		if errors.Is(err, ErrFrameTooLarge) {
			return nil, NewServiceError(ErrorRequestTooLarge,
				"request exceeds the frame limit (Client::call_large sends it in pieces)")
		}
		return nil, closedError()
	}
	if _, err := c.w.Write(frame); err != nil {
		return nil, closedError()
	}
	for {
		line, err := ReadFrame(c.br, FrameLimit)
		if err != nil {
			if errors.Is(err, ErrFrameTooLarge) {
				return nil, NewServiceError(ErrorResponseTooLarge, "the host's reply exceeds the client's frame limit")
			}
			return nil, closedError()
		}
		var f inFrame
		if json.Unmarshal(line, &f) != nil {
			continue // not a frame we can read: skipped, as the Rust loop skips other frame errors
		}
		if f.ID == nil || *f.ID != id {
			continue // a frame for another request or a connection-level error
		}
		switch f.Type {
		case "event":
			if onEvent != nil {
				onEvent(f.Event)
			}
		case "response":
			if f.OK == true {
				if len(f.Result) == 0 {
					return json.RawMessage("null"), nil
				}
				return f.Result, nil
			}
			return nil, ServiceErrorFromJSON(f.Error)
		}
	}
}

// ErrFrameTooLarge is returned by EncodeFrame and ReadFrame for a frame over the limit.
var ErrFrameTooLarge = errors.New("frame too large")

// EncodeFrame encodes v as one frame: compact JSON without HTML escaping (as serde_json writes
// it), map keys sorted, terminated by "\n". A payload over limit is ErrFrameTooLarge.
func EncodeFrame(v any, limit int) ([]byte, error) {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(v); err != nil {
		return nil, err
	}
	b := buf.Bytes() // already ends with "\n"
	if len(b)-1 > limit {
		return nil, ErrFrameTooLarge
	}
	return b, nil
}

// ReadFrame reads one non-blank line, without its terminator and one trailing "\r". A line over
// limit is drained through its newline and reported as ErrFrameTooLarge, so the stream stays on
// a frame boundary. A clean end of stream is io.EOF; one inside a line is io.ErrUnexpectedEOF.
func ReadFrame(br *bufio.Reader, limit int) ([]byte, error) {
	for {
		var buf []byte
		over := false
		for {
			chunk, err := br.ReadSlice('\n')
			if !over {
				buf = append(buf, chunk...)
				if len(buf) > limit+2 {
					over = true
					buf = nil
				}
			}
			if err == bufio.ErrBufferFull {
				continue
			}
			if err != nil {
				if errors.Is(err, io.EOF) && (len(buf) > 0 || over) {
					return nil, io.ErrUnexpectedEOF
				}
				return nil, err
			}
			break
		}
		if over {
			return nil, ErrFrameTooLarge
		}
		buf = bytes.TrimSuffix(buf, []byte("\n"))
		buf = bytes.TrimSuffix(buf, []byte("\r"))
		if len(buf) > limit {
			return nil, ErrFrameTooLarge
		}
		if len(bytes.TrimSpace(buf)) == 0 {
			continue
		}
		return buf, nil
	}
}

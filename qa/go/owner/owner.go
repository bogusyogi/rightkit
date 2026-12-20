// Package owner is a Go client of rightkit-qa's owner door, ported from
// crates/rightkit-qa/src/owner.rs (OwnerApp, Locator, WaitSpec, ClickOpts and the replies),
// owner_launch.rs (OwnerLaunch, RunningApp as App, QuitReport) and the scenario/config pieces
// Pulse's J-001 journey needs (LiveAppConfig, Scenario). PARITY.md maps every Rust item.
//
// The door is the `control-<app>-owner` service of the installed app, reached through package
// daemon. Every order carries the per-run control token under "rkAuth".
package owner

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
)

// Constants identical to owner.rs / control.rs / lib.rs of rightkit-control.
const (
	// ClientApp is the app name the runner says hello as (CLIENT_APP).
	ClientApp = "right-qa"
	// DefaultTimeout is the per-order reply budget (DEFAULT_TIMEOUT).
	DefaultTimeout = 20 * time.Second
	// MaxWaitMS caps a wait's timeoutMs (MAX_WAIT_MS).
	MaxWaitMS uint64 = 600_000
	// MaxIntervalMS caps a wait's intervalMs.
	MaxIntervalMS uint64 = 5_000
	// DefaultWaitTimeout is WaitSpec::new's timeout.
	DefaultWaitTimeout = 10 * time.Second
	// ControlProtocol is rightkit_control::PROTOCOL the runner speaks.
	ControlProtocol uint32 = 2
	// MaxAppNameLen is the longest app name (bytes).
	MaxAppNameLen = 48
	// TokenParam is the request parameter that carries the token (token::PARAM).
	TokenParam = "rkAuth"
	// TokenRefusedCode is the error code of a refused order (token::REFUSED_CODE).
	TokenRefusedCode = "unauthorized"
	// TokenHexLen is the token length in lowercase hex characters (token::HEX_LEN).
	TokenHexLen = 64
	// UserActivePrefix starts the error of a chord the control did not send (USER_ACTIVE_PREFIX).
	UserActivePrefix = "skipped: user active"
	// PaceEnv is the environment variable that sets the gap between native input events.
	PaceEnv = "RIGHTKIT_QA_PACE_MS"
)

// Error is an owner-door failure. Its text is the Rust Error(String). Cause is the daemon error
// when the failure came from the service.
type Error struct {
	Msg   string
	Cause error
}

func (e *Error) Error() string { return e.Msg }

// Unwrap exposes the daemon *ServiceError, when there is one, to errors.As.
func (e *Error) Unwrap() error { return e.Cause }

func errf(format string, args ...any) error { return &Error{Msg: fmt.Sprintf(format, args...)} }

func svcErr(e error) error { return &Error{Msg: e.Error(), Cause: e} }

// OwnerService is the daemon service name of the owner door of app.
func OwnerService(app string) string { return "control-" + app + "-owner" }

// AppNameOK is the app-name rule: 1 to 48 bytes of lowercase ASCII letters, digits and dashes.
func AppNameOK(app string) bool {
	if app == "" || len(app) > MaxAppNameLen {
		return false
	}
	for i := 0; i < len(app); i++ {
		b := app[i]
		if !(b >= 'a' && b <= 'z' || b >= '0' && b <= '9' || b == '-') {
			return false
		}
	}
	return true
}

// Params is a JSON object of an order's parameters.
type Params = map[string]any

// Float is a float64 that marshals as serde_json writes an f64 (shortest round-trip digits,
// always with a fraction or an exponent: 5 is "5.0"), so coordinates match the Rust bytes.
type Float float64

// MarshalJSON implements json.Marshaler.
func (f Float) MarshalJSON() ([]byte, error) {
	v := float64(f)
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return []byte("null"), nil
	}
	return []byte(formatRustFloat(v)), nil
}

func formatRustFloat(v float64) string {
	abs := math.Abs(v)
	if abs != 0 && (abs < 1e-5 || abs >= 1e16) {
		s := strconv.FormatFloat(v, 'e', -1, 64)
		i := strings.IndexByte(s, 'e')
		exp, _ := strconv.Atoi(s[i+1:])
		return s[:i] + "e" + strconv.Itoa(exp)
	}
	s := strconv.FormatFloat(v, 'f', -1, 64)
	if !strings.Contains(s, ".") {
		s += ".0"
	}
	return s
}

// ---------------------------------------------------------------------------------- locators

type locatorKind int

const (
	kindCSS locatorKind = iota
	kindRole
	kindText
)

// Locator says which element of the webview an order means: a CSS selector, an ARIA role with an
// optional accessible name, or the exact text of an element.
type Locator struct {
	kind  locatorKind
	value string  // selector, role or text
	name  *string // role only
}

// Css is Locator::css.
func Css(selector string) Locator { return Locator{kind: kindCSS, value: selector} }

// Text is Locator::text.
func Text(text string) Locator { return Locator{kind: kindText, value: text} }

// Role is Locator::role; name nil is Rust's None.
func Role(role string, name *string) Locator {
	return Locator{kind: kindRole, value: role, name: name}
}

// RoleNamed is Locator::role(role, Some(name)).
func RoleNamed(role, name string) Locator { return Role(role, &name) }

// Str returns &s, for Role's optional name.
func Str(s string) *string { return &s }

// JSON is Locator::to_json: {"selector":s}, {"role":{"role":r[,"name":n]}} or {"text":t}.
func (l Locator) JSON() Params {
	switch l.kind {
	case kindRole:
		inner := Params{"role": l.value}
		if l.name != nil {
			inner["name"] = *l.name
		}
		return Params{"role": inner}
	case kindText:
		return Params{"text": l.value}
	default:
		return Params{"selector": l.value}
	}
}

func (l Locator) mergeInto(p Params) {
	for k, v := range l.JSON() {
		p[k] = v
	}
}

// Describe is Locator::describe.
func (l Locator) Describe() string {
	switch l.kind {
	case kindRole:
		if l.name != nil {
			return fmt.Sprintf("role %s named `%s`", l.value, *l.name)
		}
		return "role " + l.value
	case kindText:
		return fmt.Sprintf("text `%s`", l.value)
	default:
		return fmt.Sprintf("css `%s`", l.value)
	}
}

// ------------------------------------------------------------------------------------ input

// Button is a mouse button of the webview. The zero value is left.
type Button string

// Buttons of the webview (it has no middle).
const (
	ButtonLeft  Button = "left"
	ButtonRight Button = "right"
)

func (b Button) str() string {
	if b == "" {
		return string(ButtonLeft)
	}
	return string(b)
}

// Modifier is a key held during a click.
type Modifier string

// Modifiers.
const (
	ModShift Modifier = "shift"
	ModCmd   Modifier = "cmd"
	ModAlt   Modifier = "alt"
	ModCtrl  Modifier = "ctrl"
)

// PointerPhase is the phase of a pointer order.
type PointerPhase string

// Pointer phases.
const (
	PhaseDown PointerPhase = "down"
	PhaseDrag PointerPhase = "drag"
	PhaseUp   PointerPhase = "up"
	PhaseMove PointerPhase = "move"
)

// ClickOpts are the options of a click. Go's zero value stands for Rust's default: the left
// button and one click (a Count of 0 is sent as 1).
type ClickOpts struct {
	Button    Button
	Count     uint32
	Modifiers []Modifier
}

// DefaultClickOpts is ClickOpts::default().
func DefaultClickOpts() ClickOpts { return ClickOpts{Button: ButtonLeft, Count: 1} }

// DoubleClick is ClickOpts::double().
func DoubleClick() ClickOpts { return ClickOpts{Button: ButtonLeft, Count: 2} }

// RightClick is ClickOpts::right().
func RightClick() ClickOpts { return ClickOpts{Button: ButtonRight, Count: 1} }

func (c ClickOpts) apply(p Params) {
	p["button"] = c.Button.str()
	count := c.Count
	if count == 0 {
		count = 1
	}
	p["count"] = count
	if len(c.Modifiers) > 0 {
		p["modifiers"] = modifierNames(c.Modifiers)
	}
}

func modifierNames(ms []Modifier) []string {
	out := make([]string, 0, len(ms))
	for _, m := range ms {
		out = append(out, string(m))
	}
	return out
}

// ------------------------------------------------------------------------------------- wait

// WaitState is the state a wait order waits for.
type WaitState string

// Wait states.
const (
	StatePresent   WaitState = "present"
	StateAbsent    WaitState = "absent"
	StateVisible   WaitState = "visible"
	StateHidden    WaitState = "hidden"
	StateChecked   WaitState = "checked"
	StateEnabled   WaitState = "enabled"
	StateOpen      WaitState = "open"
	StateValue     WaitState = "value"
	StateText      WaitState = "text"
	StateAttribute WaitState = "attribute"
)

// WaitSpec is one wait order: a target (one locator, or any of several), a state and bounds.
// Build it with the constructors and the chained With... methods; each returns a copy.
type WaitSpec struct {
	Target                 []Locator // one locator, or the anyOf list
	AnyOf                  bool      // Target is an anyOf list
	State                  WaitState
	Equals                 json.RawMessage // nil = none; a JSON value
	Name                   *string         // attribute name for StateAttribute
	NonEmpty               bool
	Timeout                time.Duration
	Interval               *time.Duration
	FinishHiddenAnimations bool
}

// NewWaitSpec is WaitSpec::new with one locator.
func NewWaitSpec(target Locator, state WaitState) WaitSpec {
	return WaitSpec{Target: []Locator{target}, State: state, Timeout: DefaultWaitTimeout}
}

// WaitPresent is WaitSpec::present.
func WaitPresent(l Locator) WaitSpec { return NewWaitSpec(l, StatePresent) }

// WaitAbsent is WaitSpec::absent.
func WaitAbsent(l Locator) WaitSpec { return NewWaitSpec(l, StateAbsent) }

// WaitVisible is WaitSpec::visible.
func WaitVisible(l Locator) WaitSpec { return NewWaitSpec(l, StateVisible) }

// WaitHidden is WaitSpec::hidden.
func WaitHidden(l Locator) WaitSpec { return NewWaitSpec(l, StateHidden) }

// WaitAnyOf is WaitSpec::any_of.
func WaitAnyOf(locators []Locator, state WaitState) WaitSpec {
	return WaitSpec{Target: append([]Locator(nil), locators...), AnyOf: true, State: state, Timeout: DefaultWaitTimeout}
}

// WaitAttribute is WaitSpec::attribute: the attribute name must equal value.
func WaitAttribute(l Locator, name, equals string) WaitSpec {
	s := NewWaitSpec(l, StateAttribute)
	s.Name = Str(name)
	s.Equals = jsonString(equals)
	return s
}

// WaitTextEquals is WaitSpec::text_equals.
func WaitTextEquals(l Locator, equals string) WaitSpec {
	s := NewWaitSpec(l, StateText)
	s.Equals = jsonString(equals)
	return s
}

// WaitTextNonEmpty is WaitSpec::text_non_empty.
func WaitTextNonEmpty(l Locator) WaitSpec {
	s := NewWaitSpec(l, StateText)
	s.NonEmpty = true
	return s
}

func jsonString(s string) json.RawMessage {
	b, _ := json.Marshal(s)
	return b
}

// WithEquals is WaitSpec::equals(value): value is any JSON-encodable value.
func (s WaitSpec) WithEquals(value any) WaitSpec {
	b, err := json.Marshal(value)
	if err != nil {
		b = []byte("null")
	}
	s.Equals = b
	return s
}

// WithTimeout is WaitSpec::timeout.
func (s WaitSpec) WithTimeout(d time.Duration) WaitSpec { s.Timeout = d; return s }

// WithInterval is WaitSpec::interval.
func (s WaitSpec) WithInterval(d time.Duration) WaitSpec { s.Interval = &d; return s }

// FinishingHiddenAnimations is WaitSpec::finishing_hidden_animations.
func (s WaitSpec) FinishingHiddenAnimations() WaitSpec { s.FinishHiddenAnimations = true; return s }

// Describe is WaitSpec::describe: "<locators joined by ' or '> to be <state>".
func (s WaitSpec) Describe() string {
	parts := make([]string, 0, len(s.Target))
	for _, l := range s.Target {
		parts = append(parts, l.Describe())
	}
	return fmt.Sprintf("%s to be %s", strings.Join(parts, " or "), s.State)
}

// clampMillis is (d.as_millis() as u64).clamp(lo, hi); a negative duration is the lower bound.
func clampMillis(d time.Duration, lo, hi uint64) uint64 {
	var ms uint64
	if d > 0 {
		ms = uint64(d.Milliseconds())
	}
	if ms < lo {
		return lo
	}
	if ms > hi {
		return hi
	}
	return ms
}

// TimeoutMS is the timeoutMs sent: the timeout in ms clamped to 1..=MaxWaitMS.
func (s WaitSpec) TimeoutMS() uint64 { return clampMillis(s.Timeout, 1, MaxWaitMS) }

// Params is WaitSpec::to_params: the wait order's parameters for window ("" = the default window).
func (s WaitSpec) Params(window string) Params {
	p := base(window)
	p["state"] = string(s.State)
	p["timeoutMs"] = s.TimeoutMS()
	if s.Interval != nil {
		p["intervalMs"] = clampMillis(*s.Interval, 1, MaxIntervalMS)
	}
	if s.FinishHiddenAnimations {
		p["finishHiddenAnimations"] = true
	}
	if s.Equals != nil {
		p["equals"] = s.Equals
	}
	if s.Name != nil {
		p["name"] = *s.Name
	}
	if s.NonEmpty {
		p["nonEmpty"] = true
	}
	if s.AnyOf {
		list := make([]any, 0, len(s.Target))
		for _, l := range s.Target {
			list = append(list, l.JSON())
		}
		p["anyOf"] = list
	} else if len(s.Target) > 0 {
		s.Target[0].mergeInto(p)
	}
	return p
}

// WaitReply is the reply of a wait order.
type WaitReply struct {
	Matched   bool            `json:"matched"`
	Which     int64           `json:"which"`
	ElapsedMS uint64          `json:"elapsedMs"`
	Error     json.RawMessage `json:"error"`
}

// Require is WaitReply::require: the reply when it matched, else the timeout error.
func (r WaitReply) Require(what string) (WaitReply, error) {
	if r.Matched {
		return r, nil
	}
	last := "null"
	if len(r.Error) > 0 {
		last = string(r.Error)
	}
	return r, errf("timeout after %dms waiting for %s (last: %s)", r.ElapsedMS, what, last)
}

// ------------------------------------------------------------------------------------ replies

// ElementState is the interactive state of a DOM match.
type ElementState struct {
	Checked  *bool `json:"checked"`
	Disabled *bool `json:"disabled"`
	Value    any   `json:"value"`
	Open     *bool `json:"open"`
	Focused  *bool `json:"focused"`
}

// DomMatch is one element a dom order found.
type DomMatch struct {
	Text      string         `json:"text"`
	Attrs     map[string]any `json:"attrs"`
	Visible   bool           `json:"visible"`
	Bounds    any            `json:"box"`
	State     ElementState   `json:"state"`
	Truncated bool           `json:"truncated"`
	Style     any            `json:"style"`
}

// Attr is DomMatch::attr: a string attribute, or ok false.
func (m DomMatch) Attr(name string) (string, bool) {
	s, ok := m.Attrs[name].(string)
	return s, ok
}

// Center is DomMatch::center: the middle of the box (an [x,y,w,h] array or an object with
// x|left, y|top, width|w, height|h), or ok false when there is no box or it is empty.
func (m DomMatch) Center() (x, y float64, ok bool) {
	var bx, by, bw, bh float64
	switch b := m.Bounds.(type) {
	case []any:
		var n []float64
		for _, e := range b {
			if f, isNum := e.(float64); isNum {
				n = append(n, f)
			}
		}
		if len(n) < 4 {
			return 0, 0, false
		}
		bx, by, bw, bh = n[0], n[1], n[2], n[3]
	case map[string]any:
		find := func(keys ...string) (float64, bool) {
			for _, k := range keys {
				if f, isNum := b[k].(float64); isNum {
					return f, true
				}
			}
			return 0, false
		}
		var okx, oky, okw, okh bool
		bx, okx = find("x", "left")
		by, oky = find("y", "top")
		bw, okw = find("width", "w")
		bh, okh = find("height", "h")
		if !(okx && oky && okw && okh) {
			return 0, 0, false
		}
	default:
		return 0, 0, false
	}
	if bw > 0 && bh > 0 {
		return bx + bw/2, by + bh/2, true
	}
	return 0, 0, false
}

// DomReply is the reply of a dom order.
type DomReply struct {
	Count   uint64     `json:"count"`
	Matches []DomMatch `json:"matches"`
}

// AxReply is the reply of an ax order: a webview answers with Nodes, a native window with Tree.
type AxReply struct {
	Target    *string `json:"target"`
	Nodes     []any   `json:"nodes"`
	Tree      any     `json:"tree"`
	Truncated bool    `json:"truncated"`
	Visible   *bool   `json:"visible"`
	Frame     any     `json:"frame"`
}

// Health is the reply of a health order.
type Health struct {
	App          string  `json:"app"`
	Version      string  `json:"version"`
	OwnerSession bool    `json:"ownerSession"`
	Protocol     *uint32 `json:"protocol"`
}

// NativePoint is what a native_input order points at: an AutomationId or a point.
type NativePoint struct {
	id    *string
	x, y  float64
	point bool
}

// NativeID is NativePoint::Id.
func NativeID(id string) NativePoint { return NativePoint{id: &id} }

// NativeAt is NativePoint::At.
func NativeAt(x, y float64) NativePoint { return NativePoint{x: x, y: y, point: true} }

func (n NativePoint) toJSON() any {
	if n.point {
		return Params{"x": Float(n.x), "y": Float(n.y)}
	}
	if n.id != nil {
		return *n.id
	}
	return nil
}

// NativeButton is the button of a click on a native window (it has a middle).
type NativeButton string

// Native buttons.
const (
	NativeLeft   NativeButton = "left"
	NativeMiddle NativeButton = "middle"
	NativeRight  NativeButton = "right"
)

// NativeAction is the action of a native_input order.
type NativeAction string

// Native actions.
const (
	ActionClick NativeAction = "click"
	ActionMove  NativeAction = "move"
	ActionKey   NativeAction = "key"
	ActionType  NativeAction = "type"
	ActionChord NativeAction = "chord"
)

// ChordReply is the reply to a native chord or system click: Sent, or the control refused it
// because the user is at the machine (UserActive). A refusal is not a pass and not an error.
type ChordReply struct {
	Sent       json.RawMessage
	UserActive bool
	IdleMS     uint64
	Reason     string
}

// UserActiveReason is user_active_reason: the text after UserActivePrefix when message is a
// skipped-user-active error.
func UserActiveReason(message string) (string, bool) {
	return strings.CutPrefix(message, UserActivePrefix)
}

// LeaseDecision is how an unacknowledged input was settled.
type LeaseDecision string

// Lease decisions.
const (
	LeaseDelivered LeaseDecision = "delivered"
	LeaseLost      LeaseDecision = "lost"
)

// LeaseGrant is the reply of lease_acquire.
type LeaseGrant struct {
	Epoch             uint64
	NextInputSequence uint64
	FencedEpoch       any
}

// LeaseStatus is the reply of lease_release, lease_reconcile and lease_status.
type LeaseStatus struct {
	Epoch               uint64
	Attached            bool
	NextInputSequence   uint64
	AckedInputSequence  uint64
	UnacknowledgedInput any
}

// -------------------------------------------------------------------------------------- app

// Connector opens a daemon client to the owner service (the seam a fake transport uses).
type Connector func() (*daemon.Client, error)

// OwnerApp drives the webview of an installed app through its owner door.
type OwnerApp struct {
	app     string
	service string
	token   string
	connect Connector
	alive   func(pid uint32) bool

	mu       sync.Mutex // one order at a time; guards client
	client   *daemon.Client
	endpoint atomic.Value // string

	timeout time.Duration
	paceMS  uint64
	pid     atomic.Uint32

	leaseMu sync.Mutex
	lease   *[2]uint64 // epoch, next input sequence
}

// NewOwnerApp is OwnerApp::with_token: an unconnected door client for app with the run token.
// It resolves the per-user suite the installed app's service record lives under.
func NewOwnerApp(app, token string) (*OwnerApp, error) {
	if !AppNameOK(app) {
		return nil, errf("app name `%s` must be lowercase letters, digits and dashes", app)
	}
	suite, err := daemon.PerUserDefault()
	if err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	service := OwnerService(app)
	return newOwnerApp(app, token, func() (*daemon.Client, error) {
		return daemon.Connect(suite, service, ClientApp)
	}), nil
}

// NewOwnerAppWithConnector is NewOwnerApp with the transport supplied by the caller: a fake
// in-memory daemon in tests.
func NewOwnerAppWithConnector(app, token string, connect Connector) (*OwnerApp, error) {
	if !AppNameOK(app) {
		return nil, errf("app name `%s` must be lowercase letters, digits and dashes", app)
	}
	return newOwnerApp(app, token, connect), nil
}

func newOwnerApp(app, token string, connect Connector) *OwnerApp {
	o := &OwnerApp{
		app:     app,
		service: OwnerService(app),
		token:   token,
		connect: connect,
		alive:   processAlive,
		timeout: DefaultTimeout,
		paceMS:  paceFromEnv(os.Getenv(PaceEnv)),
	}
	o.endpoint.Store("")
	return o
}

func paceFromEnv(v string) uint64 {
	n, err := strconv.ParseUint(strings.TrimSpace(v), 10, 64)
	if err != nil {
		return 0
	}
	return n
}

// ConnectOwner is OwnerApp::connect: read the token from tokenFile, attach within 5 s.
func ConnectOwner(app, tokenFile string) (*OwnerApp, error) {
	token, err := ReadTokenFile(tokenFile)
	if err != nil {
		return nil, err
	}
	o, err := NewOwnerApp(app, token)
	if err != nil {
		return nil, err
	}
	if err := o.attach(5 * time.Second); err != nil {
		return nil, err
	}
	return o, nil
}

// TryConnect is OwnerApp::try_connect: connect and check health within timeout. The error text
// is the Rust String error.
func TryConnect(app, token string, timeout time.Duration) (*OwnerApp, error) {
	o, err := NewOwnerApp(app, token)
	if err != nil {
		return nil, err
	}
	if err := o.attach(timeout); err != nil {
		return nil, err
	}
	return o, nil
}

// bounded runs f and waits at most timeout for it. A result that arrives late goes to discard.
func bounded[T any](timeout time.Duration, f func() T, discard func(T)) (T, bool) {
	ch := make(chan T, 1)
	go func() { ch <- f() }()
	t := time.NewTimer(timeout)
	defer t.Stop()
	select {
	case v := <-ch:
		return v, true
	case <-t.C:
		if discard != nil {
			go func() { discard(<-ch) }()
		}
		var zero T
		return zero, false
	}
}

type attachResult struct {
	client *daemon.Client
	health json.RawMessage
	err    error
}

func (o *OwnerApp) attach(timeout time.Duration) error {
	res, ok := bounded(timeout, func() attachResult {
		c, err := o.connect()
		if err != nil {
			return attachResult{err: errf("connect: %v", err)}
		}
		h, err := c.Call("health", WithToken(Params{}, o.token))
		if err != nil {
			c.Abort()
			return attachResult{err: errf("health: %v", err)}
		}
		return attachResult{client: c, health: h}
	}, func(r attachResult) {
		if r.client != nil {
			r.client.Abort()
		}
	})
	if !ok {
		return errf("connect/health did not finish within %dms", timeout.Milliseconds())
	}
	if res.err != nil {
		return res.err
	}
	var h Health
	if err := json.Unmarshal(res.health, &h); err != nil {
		res.client.Abort()
		return &Error{Msg: err.Error(), Cause: err}
	}
	if !h.OwnerSession {
		res.client.Abort()
		return errf("%s answers health with ownerSession false", o.service)
	}
	o.endpoint.Store(res.client.Record().Endpoint)
	o.mu.Lock()
	o.client = res.client
	o.mu.Unlock()
	return nil
}

// App is the app name; Service the daemon service name of its owner door.
func (o *OwnerApp) App() string     { return o.app }
func (o *OwnerApp) Service() string { return o.service }

// Endpoint is the endpoint the door answered at ("" before attach).
func (o *OwnerApp) Endpoint() string { return o.endpoint.Load().(string) }

// SetPid names the app process: an order is refused when it is known to have exited.
func (o *OwnerApp) SetPid(pid uint32) { o.pid.Store(pid) }

// SetRequestTimeout sets the per-order reply budget (DefaultTimeout).
func (o *OwnerApp) SetRequestTimeout(d time.Duration) { o.timeout = d }

// SetPaceMS sets the gap between native input events asked of the app.
func (o *OwnerApp) SetPaceMS(ms uint64) { o.paceMS = ms }

func isInput(method string) bool {
	switch method {
	case "click", "move", "drag", "pointer", "wheel", "key", "type", "native_input":
		return true
	}
	return false
}

func isReplayable(method string) bool {
	switch method {
	case "health", "dom", "timing", "ax", "screenshot", "move", "lease_status":
		return true
	}
	return false
}

// WithToken is token::with_token: a copy of params with the token under TokenParam.
func WithToken(params Params, token string) Params {
	out := make(Params, len(params)+1)
	for k, v := range params {
		out[k] = v
	}
	out[TokenParam] = token
	return out
}

func base(window string) Params {
	p := Params{}
	if w := strings.TrimSpace(window); w != "" {
		p["window"] = w
	}
	return p
}

func with(window string, extra Params) Params {
	p := base(window)
	for k, v := range extra {
		p[k] = v
	}
	return p
}

type callOutcome struct {
	raw json.RawMessage
	err error
}

// callBounded runs one call and waits at most timeout; on timeout the connection is aborted.
func callBounded(c *daemon.Client, method string, params Params, timeout time.Duration) (json.RawMessage, error, bool) {
	res, ok := bounded(timeout, func() callOutcome {
		raw, err := c.Call(method, params)
		return callOutcome{raw, err}
	}, nil)
	if !ok {
		c.Abort()
		return nil, nil, true
	}
	return res.raw, res.err, false
}

func (o *OwnerApp) rpc(method string, params Params) (json.RawMessage, error) {
	return o.rpcWithin(method, params, o.timeout)
}

// rpcWithin is OwnerApp::rpc_within: one order bounded by requestTimeout. An order of a dead app
// is not sent; the lease cursor and the token ride on it; a retryable failure of a replayable
// order is retried once on a fresh connection; an order with effects is never replayed.
func (o *OwnerApp) rpcWithin(method string, params Params, requestTimeout time.Duration) (json.RawMessage, error) {
	pid := o.pid.Load()
	if pid != 0 && !o.alive(pid) {
		return nil, errf("%s: the app (pid %d) has exited; the order was not sent", method, pid)
	}
	replayable := isReplayable(method)
	if isInput(method) {
		o.leaseMu.Lock()
		if o.lease != nil {
			params["leaseEpoch"] = o.lease[0]
			params["inputSequence"] = o.lease[1]
		}
		o.leaseMu.Unlock()
	}
	wired := WithToken(params, o.token)
	o.mu.Lock()
	defer o.mu.Unlock()
	for attempt := 0; attempt < 2; attempt++ {
		client := o.client
		if client == nil {
			type connected struct {
				c   *daemon.Client
				err error
			}
			r, ok := bounded(requestTimeout, func() connected {
				c, err := o.connect()
				return connected{c, err}
			}, func(r connected) {
				if r.c != nil {
					r.c.Abort()
				}
			})
			if !ok {
				return nil, errf("connecting to %s did not finish within %dms", o.service, requestTimeout.Milliseconds())
			}
			if r.err != nil {
				return nil, svcErr(r.err)
			}
			client = r.c
			o.client = client
		}
		raw, err, timedOut := callBounded(client, method, wired, requestTimeout)
		if timedOut {
			o.client = nil
			suffix := ""
			if pid != 0 && !o.alive(pid) {
				suffix = "; the app has exited"
			}
			return nil, errf("%s: no reply within %dms; connection aborted%s", method, requestTimeout.Milliseconds(), suffix)
		}
		if err == nil {
			if isInput(method) {
				o.leaseMu.Lock()
				if o.lease != nil {
					o.lease[1]++
				}
				o.leaseMu.Unlock()
			}
			return raw, nil
		}
		se, isSvc := err.(*daemon.ServiceError)
		if isSvc && se.Retryable && replayable && attempt == 0 {
			o.client = nil
			continue
		}
		if isSvc && se.Retryable {
			o.client = nil
		}
		msg := err.Error()
		if !replayable {
			msg += fmt.Sprintf(" (not replayed: %s has effects and the first attempt may have been applied)", method)
		}
		return nil, &Error{Msg: msg, Cause: err}
	}
	return nil, errf("owner rpc failed")
}

// call is OwnerApp::json: an order whose reply with "ok":false is an error.
func (o *OwnerApp) call(method string, params Params) (json.RawMessage, error) {
	raw, err := o.rpc(method, params)
	if err != nil {
		return nil, err
	}
	return okOrError(method, raw)
}

func okOrError(method string, raw json.RawMessage) (json.RawMessage, error) {
	var m map[string]any
	if json.Unmarshal(raw, &m) == nil {
		if ok, has := m["ok"]; has && ok == false {
			msg, isStr := m["error"].(string)
			if !isStr {
				msg = "unknown error"
			}
			return nil, errf("%s: %s", method, msg)
		}
	}
	return raw, nil
}

func (o *OwnerApp) paced(p Params) Params {
	if o.paceMS > 0 {
		p["paceMs"] = o.paceMS
	}
	return p
}

func decode(raw json.RawMessage, v any) error {
	if err := json.Unmarshal(raw, v); err != nil {
		return &Error{Msg: err.Error(), Cause: err}
	}
	return nil
}

// decodeNumbers decodes a JSON object keeping numbers exact (json.Number), so an integer field
// is read as serde_json's as_u64 reads it: a float such as 800.0 is not an integer.
func decodeNumbers(raw json.RawMessage) map[string]any {
	dec := json.NewDecoder(strings.NewReader(string(raw)))
	dec.UseNumber()
	var m map[string]any
	if dec.Decode(&m) != nil {
		return nil
	}
	return m
}

func asU64(v any) (uint64, bool) {
	n, ok := v.(json.Number)
	if !ok {
		return 0, false
	}
	u, err := strconv.ParseUint(string(n), 10, 64)
	return u, err == nil
}

// Health is OwnerApp::health: the app's health, checked to speak ControlProtocol.
func (o *OwnerApp) Health(window string) (Health, error) {
	raw, err := o.call("health", base(window))
	if err != nil {
		return Health{}, err
	}
	var h Health
	if err := decode(raw, &h); err != nil {
		return Health{}, err
	}
	if h.Protocol == nil || *h.Protocol != ControlProtocol {
		got := "none (older than 0.6.2)"
		if h.Protocol != nil {
			got = strconv.FormatUint(uint64(*h.Protocol), 10)
		}
		return Health{}, errf("the app's control service speaks protocol %s, this runner speaks %d: pin the same rightkit-control release in the app and the runner", got, ControlProtocol)
	}
	return h, nil
}

// Dom is OwnerApp::dom: the elements a locator matches (all of them, or the first).
func (o *OwnerApp) Dom(l Locator, all bool, window string) (DomReply, error) {
	return o.DomStyled(l, all, nil, window)
}

// DomStyled is OwnerApp::dom_styled: Dom with computed styles read for each match.
func (o *OwnerApp) DomStyled(l Locator, all bool, styles []string, window string) (DomReply, error) {
	p := base(window)
	l.mergeInto(p)
	p["all"] = all
	if len(styles) > 0 {
		p["styles"] = styles
	}
	raw, err := o.call("dom", p)
	if err != nil {
		return DomReply{}, err
	}
	var r DomReply
	if err := decode(raw, &r); err != nil {
		return DomReply{}, err
	}
	return r, nil
}

// Timing is OwnerApp::timing: the raw reply.
func (o *OwnerApp) Timing(window string) (json.RawMessage, error) {
	return o.call("timing", base(window))
}

// Eval runs a scripted invoke through the control service's "eval" method (embedded/mod.rs "eval"):
// js is a function body whose returned value comes back as JSON; the reply is {"ok":true,"value":...}.
// The script is the journey's own; the service gates it as a Script effect.
func (o *OwnerApp) Eval(js, window string) (json.RawMessage, error) {
	p := base(window)
	p["js"] = js
	raw, err := o.call("eval", p)
	if err != nil {
		return nil, err
	}
	var r struct {
		Value json.RawMessage `json:"value"`
	}
	if err := decode(raw, &r); err != nil {
		return nil, err
	}
	return r.Value, nil
}

// DomOne is OwnerApp::dom_one: the one element a locator matches; none or several is an error.
func (o *OwnerApp) DomOne(l Locator, window string) (DomMatch, error) {
	r, err := o.Dom(l, false, window)
	if err != nil {
		return DomMatch{}, err
	}
	switch r.Count {
	case 0:
		return DomMatch{}, errf("%s matched no element", l.Describe())
	case 1:
		if len(r.Matches) == 0 {
			return DomMatch{}, errf("dom reported one match and returned none")
		}
		return r.Matches[0], nil
	default:
		return DomMatch{}, errf("%s matched %d elements, not one", l.Describe(), r.Count)
	}
}

// Wait is OwnerApp::wait: one wait order. The reply budget is the spec's timeout plus the
// request timeout. A wait that did not match is a reply with Matched false, not an error.
func (o *OwnerApp) Wait(spec WaitSpec, window string) (WaitReply, error) {
	budget := spec.Timeout + o.timeout
	raw, err := o.rpcWithin("wait", spec.Params(window), budget)
	if err != nil {
		return WaitReply{}, err
	}
	raw, err = okOrError("wait", raw)
	if err != nil {
		return WaitReply{}, err
	}
	var r WaitReply
	if err := decode(raw, &r); err != nil {
		return WaitReply{}, err
	}
	return r, nil
}

// WaitFor is OwnerApp::wait_for: Wait, and a timeout is an error.
func (o *OwnerApp) WaitFor(spec WaitSpec, window string) (WaitReply, error) {
	r, err := o.Wait(spec, window)
	if err != nil {
		return WaitReply{}, err
	}
	return r.Require(spec.Describe())
}

// ClickAt is OwnerApp::click_at.
func (o *OwnerApp) ClickAt(x, y float64, opts ClickOpts, window string) error {
	p := with(window, Params{"x": Float(x), "y": Float(y)})
	opts.apply(p)
	_, err := o.call("click", o.paced(p))
	return err
}

// Click is OwnerApp::click: click the element a locator matches.
func (o *OwnerApp) Click(l Locator, opts ClickOpts, window string) error {
	p := base(window)
	l.mergeInto(p)
	opts.apply(p)
	_, err := o.call("click", o.paced(p))
	return err
}

// Key is OwnerApp::key: a key spec such as "Enter" or "ctrl+a".
func (o *OwnerApp) Key(spec, window string) error {
	_, err := o.call("key", o.paced(with(window, Params{"key": spec})))
	return err
}

// TypeText is OwnerApp::type_text.
func (o *OwnerApp) TypeText(text, window string) error {
	_, err := o.call("type", o.paced(with(window, Params{"text": text})))
	return err
}

// MoveTo is OwnerApp::move_to.
func (o *OwnerApp) MoveTo(x, y float64, window string) error {
	_, err := o.call("move", with(window, Params{"x": Float(x), "y": Float(y)}))
	return err
}

// Drag is OwnerApp::drag.
func (o *OwnerApp) Drag(fromX, fromY, toX, toY float64, steps uint32, window string) error {
	p := with(window, Params{"x1": Float(fromX), "y1": Float(fromY), "x2": Float(toX), "y2": Float(toY), "steps": steps})
	_, err := o.call("drag", o.paced(p))
	return err
}

// Pointer is OwnerApp::pointer.
func (o *OwnerApp) Pointer(phase PointerPhase, x, y float64, button Button, modifiers []Modifier, window string) error {
	p := with(window, Params{
		"phase":     string(phase),
		"x":         Float(x),
		"y":         Float(y),
		"button":    button.str(),
		"modifiers": modifierNames(modifiers),
	})
	_, err := o.call("pointer", p)
	return err
}

// Wheel is OwnerApp::wheel.
func (o *OwnerApp) Wheel(x, y, dx, dy float64, window string) error {
	_, err := o.call("wheel", with(window, Params{"x": Float(x), "y": Float(y), "dx": Float(dx), "dy": Float(dy)}))
	return err
}

// NativeInput is OwnerApp::native_input: input to a native window (label) of the app. target is
// optional (nil), as are text and key ("" = absent).
func (o *OwnerApp) NativeInput(label string, action NativeAction, target *NativePoint, text, key string) (json.RawMessage, error) {
	p := Params{"label": label, "action": string(action)}
	if target != nil {
		p["target"] = target.toJSON()
	}
	if text != "" {
		p["text"] = text
	}
	if key != "" {
		p["key"] = key
	}
	return o.call("native_input", o.paced(p))
}

// NativeChord is OwnerApp::native_chord: a key chord as real system input, sent only while the
// user is idle.
func (o *OwnerApp) NativeChord(label, key string) (ChordReply, error) {
	p := Params{"label": label, "action": string(ActionChord), "key": key, "requires_idle": true}
	raw, err := o.rpc("native_input", o.paced(p))
	if err != nil {
		return ChordReply{}, err
	}
	return sentOrUserActive(raw)
}

// NativeClick is OwnerApp::native_click: a click with a button on a native window; with system
// it is real system input, sent only while the user is idle.
func (o *OwnerApp) NativeClick(label string, target NativePoint, button NativeButton, system bool) (ChordReply, error) {
	p := Params{"label": label, "action": string(ActionClick), "target": target.toJSON(), "button": string(button)}
	if system {
		p["requires_idle"] = true
	}
	raw, err := o.rpc("native_input", o.paced(p))
	if err != nil {
		return ChordReply{}, err
	}
	return sentOrUserActive(raw)
}

func sentOrUserActive(raw json.RawMessage) (ChordReply, error) {
	m := decodeNumbers(raw)
	if code, _ := m["code"].(string); code == "user_active" {
		idle, _ := asU64(m["idle_ms"])
		reason, isStr := m["reason"].(string)
		if !isStr {
			reason = "idle"
		}
		return ChordReply{UserActive: true, IdleMS: idle, Reason: reason}, nil
	}
	sent, err := okOrError("native_input", raw)
	if err != nil {
		return ChordReply{}, err
	}
	return ChordReply{Sent: sent}, nil
}

// ProbeTokenRequired is OwnerApp::probe_token_required: prove the door enforces the run token.
// A health order without one must be refused with "unauthorized"; that code is returned.
func (o *OwnerApp) ProbeTokenRequired() (string, error) {
	type probe struct {
		raw json.RawMessage
		err error
	}
	res, ok := bounded(o.timeout, func() probe {
		c, err := o.connect()
		if err != nil {
			return probe{err: err}
		}
		defer c.Abort()
		raw, err := c.Call("health", Params{})
		return probe{raw, err}
	}, nil)
	if !ok {
		return "", errf("token-less probe: no reply within %dms", o.timeout.Milliseconds())
	}
	if res.err == nil {
		return "", errf("the owner door answered a token-less order (%s): the run token is not enforced", string(res.raw))
	}
	if se, isSvc := res.err.(*daemon.ServiceError); isSvc && se.Code == TokenRefusedCode {
		return se.Code, nil
	}
	return "", errf("token-less probe failed for a reason other than refusal: %v", res.err)
}

// SetViewport is OwnerApp::set_viewport: the settled inner size after placement.
func (o *OwnerApp) SetViewport(width, height uint32, window string) (uint32, uint32, error) {
	raw, err := o.call("set_viewport", with(window, Params{"width": width, "height": height}))
	if err != nil {
		return 0, 0, err
	}
	return settledViewportSize(raw)
}

func settledViewportSize(raw json.RawMessage) (uint32, uint32, error) {
	m := decodeNumbers(raw)
	if m["settled"] != true || m["placementTimedOut"] != false {
		return 0, 0, errf("set_viewport did not settle after placement: %s", compactJSON(raw))
	}
	dim := func(key string) (uint32, error) {
		n, ok := asU64(m[key])
		if !ok || n == 0 || n > math.MaxUint32 {
			return 0, errf("set_viewport returned invalid %s", key)
		}
		return uint32(n), nil
	}
	w, err := dim("innerWidth")
	if err != nil {
		return 0, 0, err
	}
	h, err := dim("innerHeight")
	if err != nil {
		return 0, 0, err
	}
	return w, h, nil
}

func compactJSON(raw json.RawMessage) string {
	var v any
	dec := json.NewDecoder(strings.NewReader(string(raw)))
	dec.UseNumber()
	if dec.Decode(&v) != nil {
		return string(raw)
	}
	b, err := json.Marshal(v)
	if err != nil {
		return string(raw)
	}
	return string(b)
}

// Focus is OwnerApp::focus: bring the window to the front.
func (o *OwnerApp) Focus(window string) (json.RawMessage, error) {
	return o.call("focus", base(window))
}

// Ax is OwnerApp::ax: the accessibility tree of the webview (target "") or of a native window.
func (o *OwnerApp) Ax(target, window string) (AxReply, error) {
	p := base(window)
	if target != "" {
		p["target"] = target
	}
	raw, err := o.call("ax", p)
	if err != nil {
		return AxReply{}, err
	}
	var r AxReply
	if err := decode(raw, &r); err != nil {
		return AxReply{}, err
	}
	return r, nil
}

// Tree reads the accessibility tree: the same order as Ax.
func (o *OwnerApp) Tree(target, window string) (AxReply, error) { return o.Ax(target, window) }

// Screenshot is OwnerApp::screenshot: PNG bytes of the webview or a native window; mask lists
// selectors the control blacks out. A door that does not redact is refused.
func (o *OwnerApp) Screenshot(target string, mask []string, window string) ([]byte, error) {
	p := with(window, Params{"inline": true})
	if target != "" {
		p["target"] = target
	}
	if len(mask) > 0 {
		p["mask"] = mask
	}
	raw, err := o.call("screenshot", p)
	if err != nil {
		return nil, err
	}
	m := decodeNumbers(raw)
	if _, ok := asU64(m["masked"]); !ok {
		return nil, errf("owner door does not redact screenshots; capture refused")
	}
	data, ok := m["data"].(string)
	if !ok {
		return nil, errf("screenshot returned no inline data")
	}
	body, ok := Base64Decode(data)
	if !ok {
		return nil, errf("screenshot data is not valid base64")
	}
	if len(body) < 8 || string(body[1:4]) != "PNG" {
		return nil, errf("screenshot order did not return a PNG")
	}
	return body, nil
}

// ScreenshotTo is OwnerApp::screenshot_to.
func (o *OwnerApp) ScreenshotTo(path, target, window string) (string, error) {
	png, err := o.Screenshot(target, nil, window)
	if err != nil {
		return "", err
	}
	if dir := dirOf(path); dir != "" {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return "", &Error{Msg: err.Error(), Cause: err}
		}
	}
	if err := os.WriteFile(path, png, 0o644); err != nil {
		return "", &Error{Msg: err.Error(), Cause: err}
	}
	return path, nil
}

// Base64Decode is util::base64_decode: standard alphabet, padding, CR, LF and spaces ignored.
func Base64Decode(s string) ([]byte, bool) {
	var clean strings.Builder
	for i := 0; i < len(s); i++ {
		switch c := s[i]; {
		case c == '=' || c == '\n' || c == '\r' || c == ' ':
			continue
		case c >= 'A' && c <= 'Z' || c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '+' || c == '/':
			clean.WriteByte(c)
		default:
			return nil, false
		}
	}
	out, err := base64.RawStdEncoding.DecodeString(clean.String())
	if err != nil {
		// A trailing group of one character carries no whole byte; the Rust loop drops it.
		s2 := clean.String()
		if len(s2)%4 == 1 {
			out, err = base64.RawStdEncoding.DecodeString(s2[:len(s2)-1])
		}
		if err != nil {
			return nil, false
		}
	}
	return out, true
}

func dirOf(path string) string {
	i := strings.LastIndexAny(path, `/\`)
	if i <= 0 {
		return ""
	}
	return path[:i]
}

// LeaseAcquire is OwnerApp::lease_acquire; reconcile "" sends none.
func (o *OwnerApp) LeaseAcquire(reconcile LeaseDecision, window string) (LeaseGrant, error) {
	p := base(window)
	if reconcile != "" {
		p["reconcile"] = string(reconcile)
	}
	raw, err := o.call("lease_acquire", p)
	if err != nil {
		return LeaseGrant{}, err
	}
	m := decodeNumbers(raw)
	epoch, ok := asU64(m["leaseEpoch"])
	if !ok {
		return LeaseGrant{}, errf("missing field `leaseEpoch`")
	}
	next, ok := asU64(m["nextInputSequence"])
	if !ok {
		return LeaseGrant{}, errf("missing field `nextInputSequence`")
	}
	g := LeaseGrant{Epoch: epoch, NextInputSequence: next, FencedEpoch: m["fencedEpoch"]}
	o.leaseMu.Lock()
	o.lease = &[2]uint64{g.Epoch, g.NextInputSequence}
	o.leaseMu.Unlock()
	return g, nil
}

func leaseStatusOf(raw json.RawMessage) (LeaseStatus, error) {
	m := decodeNumbers(raw)
	epoch, ok := asU64(m["leaseEpoch"])
	if !ok {
		return LeaseStatus{}, errf("missing field `leaseEpoch`")
	}
	attached, ok := m["attached"].(bool)
	if !ok {
		return LeaseStatus{}, errf("missing field `attached`")
	}
	next, _ := asU64(m["nextInputSequence"])
	acked, _ := asU64(m["ackedInputSequence"])
	return LeaseStatus{Epoch: epoch, Attached: attached, NextInputSequence: next, AckedInputSequence: acked, UnacknowledgedInput: m["unacknowledgedInput"]}, nil
}

// LeaseRelease is OwnerApp::lease_release.
func (o *OwnerApp) LeaseRelease(epoch uint64, window string) (LeaseStatus, error) {
	raw, err := o.call("lease_release", with(window, Params{"leaseEpoch": epoch}))
	if err != nil {
		return LeaseStatus{}, err
	}
	o.leaseMu.Lock()
	o.lease = nil
	o.leaseMu.Unlock()
	return leaseStatusOf(raw)
}

// LeaseReconcile is OwnerApp::lease_reconcile.
func (o *OwnerApp) LeaseReconcile(epoch uint64, decision LeaseDecision, window string) (LeaseStatus, error) {
	raw, err := o.call("lease_reconcile", with(window, Params{"leaseEpoch": epoch, "decision": string(decision)}))
	if err != nil {
		return LeaseStatus{}, err
	}
	st, err := leaseStatusOf(raw)
	if err != nil {
		return LeaseStatus{}, err
	}
	if st.Attached {
		o.leaseMu.Lock()
		o.lease = &[2]uint64{st.Epoch, st.NextInputSequence}
		o.leaseMu.Unlock()
	}
	return st, nil
}

// LeaseStatus is OwnerApp::lease_status.
func (o *OwnerApp) LeaseStatus(window string) (LeaseStatus, error) {
	raw, err := o.call("lease_status", base(window))
	if err != nil {
		return LeaseStatus{}, err
	}
	return leaseStatusOf(raw)
}

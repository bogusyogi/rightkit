package webdriver

import (
	"encoding/base64"
	"fmt"
	"net/http"
	"net/url"
	"time"
)

const (
	SpringboardBundleID = "com.apple.springboard"

	AppNotRunning          = 1
	AppBackgroundSuspended = 2
	AppBackground          = 3
	AppForeground          = 4
)

type Capabilities struct {
	BundleID        string
	DeviceName      string
	PlatformVersion string
	UDID            string
	AutoLaunch      bool
	NoReset         bool
	Arguments       []string
	Environment     map[string]string
	Extra           map[string]any
}

func (c Capabilities) wire() map[string]any {
	always := map[string]any{
		"platformName":             "iOS",
		"appium:automationName":    "XCUITest",
		"appium:autoLaunch":        c.AutoLaunch,
		"appium:noReset":           c.NoReset,
		"appium:newCommandTimeout": 600,
	}
	if c.BundleID != "" {
		always["appium:bundleId"] = c.BundleID
	}
	if c.DeviceName != "" {
		always["appium:deviceName"] = c.DeviceName
	}
	if c.PlatformVersion != "" {
		always["appium:platformVersion"] = c.PlatformVersion
	}
	if c.UDID != "" {
		always["appium:udid"] = c.UDID
	}
	if len(c.Arguments) > 0 || len(c.Environment) > 0 {
		process := map[string]any{}
		if len(c.Arguments) > 0 {
			process["args"] = c.Arguments
		}
		if len(c.Environment) > 0 {
			process["env"] = c.Environment
		}
		always["appium:processArguments"] = process
	}
	for key, value := range c.Extra {
		always[key] = value
	}
	return map[string]any{"capabilities": map[string]any{"alwaysMatch": always}}
}

type Session struct {
	client   *Client
	ID       string
	BundleID string
}

func (c *Client) NewSession(caps Capabilities) (*Session, error) {
	var created struct {
		SessionID string `json:"sessionId"`
	}
	if err := c.do(http.MethodPost, "/session", caps.wire(), &created); err != nil {
		return nil, err
	}
	if created.SessionID == "" {
		return nil, fmt.Errorf("webdriver created a session without an id")
	}
	return &Session{client: c, ID: created.SessionID, BundleID: caps.BundleID}, nil
}

func (s *Session) path(suffix string) string {
	return "/session/" + url.PathEscape(s.ID) + suffix
}

func (s *Session) Delete() error {
	return s.client.do(http.MethodDelete, s.path(""), nil, nil)
}

func (s *Session) Execute(script string, argument any, out any) error {
	args := []any{}
	if argument != nil {
		args = append(args, argument)
	}
	return s.client.do(http.MethodPost, s.path("/execute/sync"), map[string]any{"script": script, "args": args}, out)
}

func (s *Session) Mobile(command string, argument map[string]any, out any) error {
	return s.Execute("mobile: "+command, argument, out)
}

func (s *Session) SetSettings(settings map[string]any) error {
	return s.client.do(http.MethodPost, s.path("/appium/settings"), map[string]any{"settings": settings}, nil)
}

func (s *Session) Screenshot() ([]byte, error) {
	var encoded string
	if err := s.client.do(http.MethodGet, s.path("/screenshot"), nil, &encoded); err != nil {
		return nil, err
	}
	return base64.StdEncoding.DecodeString(encoded)
}

func (s *Session) Source() (string, error) {
	var source string
	err := s.client.do(http.MethodGet, s.path("/source"), nil, &source)
	return source, err
}

type Rect struct {
	X      float64 `json:"x"`
	Y      float64 `json:"y"`
	Width  float64 `json:"width"`
	Height float64 `json:"height"`
}

func (r Rect) MinX() float64 { return r.X }
func (r Rect) MaxX() float64 { return r.X + r.Width }
func (r Rect) MinY() float64 { return r.Y }
func (r Rect) MaxY() float64 { return r.Y + r.Height }
func (r Rect) MidY() float64 { return r.Y + r.Height/2 }

func (s *Session) WindowRect() (Rect, error) {
	var rect Rect
	err := s.client.do(http.MethodGet, s.path("/window/rect"), nil, &rect)
	return rect, err
}

func (s *Session) bundle(bundleID string) string {
	if bundleID != "" {
		return bundleID
	}
	return s.BundleID
}

func (s *Session) LaunchApp(bundleID string, arguments []string, environment map[string]string) error {
	argument := map[string]any{"bundleId": s.bundle(bundleID)}
	if len(arguments) > 0 {
		argument["arguments"] = arguments
	}
	if len(environment) > 0 {
		argument["environment"] = environment
	}
	return s.Mobile("launchApp", argument, nil)
}

func (s *Session) TerminateApp(bundleID string) (bool, error) {
	var terminated bool
	err := s.Mobile("terminateApp", map[string]any{"bundleId": s.bundle(bundleID)}, &terminated)
	return terminated, err
}

func (s *Session) ActivateApp(bundleID string) error {
	return s.Mobile("activateApp", map[string]any{"bundleId": s.bundle(bundleID)}, nil)
}

func (s *Session) AppState(bundleID string) (int, error) {
	var state int
	err := s.Mobile("queryAppState", map[string]any{"bundleId": s.bundle(bundleID)}, &state)
	return state, err
}

func (s *Session) WaitForAppState(bundleID string, state int, timeout time.Duration) (bool, error) {
	return Until(timeout, PollInterval, func() (bool, error) {
		current, err := s.AppState(bundleID)
		return current == state, err
	})
}

func (s *Session) DeepLink(link string, bundleID string) error {
	return s.Mobile("deepLink", map[string]any{"url": link, "bundleId": s.bundle(bundleID)}, nil)
}

func (s *Session) PressButton(name string) error {
	return s.Mobile("pressButton", map[string]any{"name": name}, nil)
}

func (s *Session) Lock() error {
	return s.Mobile("lock", nil, nil)
}

func (s *Session) Unlock() error {
	return s.Mobile("unlock", nil, nil)
}

func (s *Session) KeyboardShown() (bool, error) {
	var shown bool
	err := s.Mobile("isKeyboardShown", nil, &shown)
	return shown, err
}

func (s *Session) HideKeyboard() error {
	return s.Mobile("hideKeyboard", nil, nil)
}

func (s *Session) TapPoint(x float64, y float64) error {
	return s.Mobile("tap", map[string]any{"x": x, "y": y}, nil)
}

func (s *Session) TouchAndHoldPoint(x float64, y float64, seconds float64) error {
	return s.Mobile("touchAndHold", map[string]any{"x": x, "y": y, "duration": seconds}, nil)
}

func (s *Session) Drag(fromX float64, fromY float64, toX float64, toY float64, seconds float64) error {
	return s.Mobile("dragFromToForDuration", map[string]any{
		"fromX": fromX, "fromY": fromY, "toX": toX, "toY": toY, "duration": seconds,
	}, nil)
}

func (s *Session) SwipeScreen(direction string) error {
	window, err := s.WindowRect()
	if err != nil {
		return err
	}
	midX := window.Width / 2
	midY := window.Height / 2
	switch direction {
	case "up":
		return s.Drag(midX, window.Height*0.8, midX, window.Height*0.2, 0.1)
	case "down":
		return s.Drag(midX, window.Height*0.2, midX, window.Height*0.8, 0.1)
	case "left":
		return s.Drag(window.Width*0.9, midY, window.Width*0.1, midY, 0.1)
	case "right":
		return s.Drag(window.Width*0.1, midY, window.Width*0.9, midY, 0.1)
	}
	return fmt.Errorf("unknown swipe direction %q", direction)
}

func (s *Session) AlertText() (string, error) {
	var text string
	err := s.client.do(http.MethodGet, s.path("/alert/text"), nil, &text)
	return text, err
}

func (s *Session) AcceptAlert() error {
	return s.client.do(http.MethodPost, s.path("/alert/accept"), nil, nil)
}

func (s *Session) DismissAlert() error {
	return s.client.do(http.MethodPost, s.path("/alert/dismiss"), nil, nil)
}

func (s *Session) TapAlertButton(label string) error {
	return s.Mobile("alert", map[string]any{"action": "accept", "buttonLabel": label}, nil)
}

func (s *Session) AlertButtons() ([]string, error) {
	var buttons []string
	err := s.Mobile("alert", map[string]any{"action": "getButtons"}, &buttons)
	return buttons, err
}

func (s *Session) Pasteboard(content string) error {
	return s.Mobile("setPasteboard", map[string]any{"content": base64.StdEncoding.EncodeToString([]byte(content)), "encoding": "utf8"}, nil)
}

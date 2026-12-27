package rightctl

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// FreshEvidence makes a folder under root for one run of journey, to be that run's Config.EvidenceRoot.
func FreshEvidence(t testing.TB, root, journey string) string {
	t.Helper()
	check := func(err error) {
		t.Helper()
		if err != nil {
			t.Fatalf("evidence folder: %v", err)
		}
	}
	check(os.MkdirAll(root, 0o755))
	fresh, err := os.MkdirTemp(root, journey+"-")
	check(err)
	fresh, err = filepath.Abs(fresh)
	check(err)
	t.Logf("evidence in %s", fresh)
	return fresh
}

// Evidence is the folder of this journey's screenshots.
func (s *Session) Evidence() string { return s.evidence }

// EventLog is Config.EventLog and its length before the app started: what lies after it is this session's.
func (s *Session) EventLog() (path string, from int64) { return s.config.EventLog, s.eventFrom }

// DesktopWindow is a window of the desktop as right-ctl lists it.
type DesktopWindow struct {
	ID       uint64 `json:"window_id"`
	Pid      uint32 `json:"pid"`
	Owner    string `json:"owner"`
	Title    string `json:"title"`
	OnScreen bool   `json:"on_screen"`
}

// DesktopWindows is every window, on screen or not, whose owner's name holds program, ignoring case. No such window is
// an error.
func (s *Session) DesktopWindows(program string) ([]DesktopWindow, error) {
	answer, err := rightCtl(s.config.RightCtl, []string{"run"},
		[]map[string]any{{"tool": "desktop.windows", "args": map[string]any{"on_screen_only": false}}})
	if err != nil {
		return nil, fmt.Errorf("desktop.windows: %w", err)
	}
	var replies []struct {
		OK     bool            `json:"ok"`
		Result []DesktopWindow `json:"result"`
	}
	if err := json.Unmarshal(answer, &replies); err != nil || len(replies) != 1 || !replies[0].OK {
		return nil, fmt.Errorf("right-ctl run desktop.windows: no list of windows")
	}
	var found []DesktopWindow
	for _, window := range replies[0].Result {
		if strings.Contains(strings.ToLower(window.Owner), strings.ToLower(program)) {
			found = append(found, window)
		}
	}
	if len(found) == 0 {
		return nil, fmt.Errorf("right-ctl run desktop.windows lists no window of %s", program)
	}
	return found, nil
}

// Pids is the processes that own windows, each once, in the order first seen.
func Pids(windows []DesktopWindow) []uint32 {
	var pids []uint32
	for _, window := range windows {
		if !slices.Contains(pids, window.Pid) {
			pids = append(pids, window.Pid)
		}
	}
	return pids
}

// Refusal sends an order that the dev entry's door may refuse. It says whether the door took it and, when it did not,
// the door's code and whole message. The message can quote the order, so this is for refusal checks only.
func (s *Session) Refusal(method string, params map[string]any) (accepted bool, refusal, message string, err error) {
	orders := []step{{method, params}}
	if err := s.config.refuseNever(orders); err != nil {
		return false, "", "", err
	}
	answer, err := qa(s.config, "do", nil, s.config.addressed(orders))
	if err != nil {
		return false, "", "", fmt.Errorf("right-ctl qa do did not carry the %s order: %w", method, err)
	}
	var replies []struct {
		OK    bool `json:"ok"`
		Error struct {
			Message string `json:"message"`
		} `json:"error"`
	}
	if err := json.Unmarshal(answer, &replies); err != nil || len(replies) != 1 {
		return false, "", "", fmt.Errorf("the %s order has no single reply: %v", method, err)
	}
	if replies[0].OK {
		return true, "", "", nil
	}
	message = replies[0].Error.Message
	rest, named := strings.CutPrefix(message, method+": ")
	refusal, _, coded := strings.Cut(rest, ": ")
	if !named || !coded {
		return false, "", "", fmt.Errorf("the %s order got no refusal from the door: %s", method, message)
	}
	return false, refusal, message, nil
}

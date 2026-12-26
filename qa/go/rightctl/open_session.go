package rightctl

// What right-ctl keeps of the open session, and the health a journey asks for before it types anything.

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
)

// RequireHealth ends the test unless the control service answers in an owner session, for the config's app.
func (s *Session) RequireHealth() {
	s.t.Helper()
	answer, err := s.Do("health", nil)
	if err != nil {
		s.t.Fatalf("the control service reports health: %v", err)
	}
	var health struct {
		App          string `json:"app"`
		OwnerSession bool   `json:"ownerSession"`
	}
	if err := json.Unmarshal(answer, &health); err != nil {
		s.t.Fatalf("read the health answer: %v", err)
	}
	if !health.OwnerSession {
		s.t.Fatalf("the control service did not report an owner session")
	}
	if health.App != s.config.App {
		s.t.Fatalf("the control service answers for `%s`, not `%s`", health.App, s.config.App)
	}
}

// SessionFolder is where right-ctl keeps app's open session and the dev app's log.
func SessionFolder(t testing.TB, app string) string {
	t.Helper()
	suite, err := daemon.PerUserDefault()
	if err != nil {
		t.Fatalf("find the suite folder: %v", err)
	}
	return filepath.Join(suite.ServiceDir("control-"+app+"-owner"), "session")
}

// AppPid is the process id of app's open session, or the reason it is unknown. The record also holds the session's
// token, which is not read.
func AppPid(t testing.TB, app string) string {
	t.Helper()
	text, err := os.ReadFile(filepath.Join(SessionFolder(t, app), "session.json"))
	if err != nil {
		return fmt.Sprintf("unavailable (right-ctl's session record cannot be read: %v)", err)
	}
	var record struct {
		Pid uint32 `json:"pid"`
	}
	if err := json.Unmarshal(text, &record); err != nil || record.Pid == 0 {
		return "unavailable (right-ctl's session record names no pid)"
	}
	return strconv.FormatUint(uint64(record.Pid), 10)
}

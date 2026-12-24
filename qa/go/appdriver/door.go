package appdriver

// What a journey reads of a running app's control door: the process behind it, its health and its refusals. The
// journey names the service and the client, and judges what comes back.

import (
	"encoding/json"
	"fmt"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
	"github.com/bogusyogi/rightkit/qa/go/journeys"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Door is what a service's door named while it was open.
type Door struct {
	PID     uint32
	options daemon.ConnectOptions
}

// ReadDoor connects to service as client on the user's suite, where the real app listens, reads the process it names and
// hangs up; a door that names no process is an error. It skips the test as BLOCKED unless the environment variable optIn
// is 1.
func ReadDoor(t testing.TB, optIn, service, client string) (Door, error) {
	t.Helper()
	journeys.Gate(t, optIn, "this connects to the service on the user's own suite")
	suite, err := daemon.PerUserDefault()
	if err != nil {
		return Door{}, err
	}
	return openDoor(daemon.ConnectOptions{Suite: suite, Service: service, App: client, Deadline: daemon.DefaultDeadline})
}

func openDoor(options daemon.ConnectOptions) (Door, error) {
	conn, err := daemon.ConnectWith(options)
	if err != nil {
		return Door{}, err
	}
	defer conn.Close()
	pid := conn.Record().PID
	if pid == 0 {
		return Door{}, fmt.Errorf("the %s door names no process", options.Service)
	}
	return Door{PID: pid, options: options}, nil
}

// Running says whether the door named a process and that process lives.
func (d Door) Running() bool { return d.PID != 0 && owner.ProcessAlive(d.PID) }

// Listening says whether the door still takes a connection.
func (d Door) Listening() bool {
	conn, err := daemon.ConnectWith(d.options)
	if err != nil {
		return false
	}
	conn.Close()
	return true
}

// Health is what the health order of a dev entry answers; Raw is the whole answer.
type Health struct {
	OK           bool            `json:"ok"`
	App          string          `json:"app"`
	Version      string          `json:"version"`
	OwnerSession bool            `json:"ownerSession"`
	Raw          json.RawMessage `json:"-"`
}

// ReadHealth sends the health order and reads its answer; an answer whose ok is not true is an error.
func ReadHealth(s Doer) (Health, error) {
	var health Health
	raw, err := s.Do("health", nil)
	if err != nil {
		return health, err
	}
	if err := json.Unmarshal(raw, &health); err != nil {
		return health, err
	}
	health.Raw = raw
	if !health.OK {
		return health, fmt.Errorf("health.ok is not true: %s", raw)
	}
	return health, nil
}

// RequireHealth fails the test unless the door answers health with ok true.
func RequireHealth(t owner.TB, s Doer) {
	t.Helper()
	if _, err := ReadHealth(s); err != nil {
		t.Fatalf("the owner door answers health: %v", err)
	}
}

// RequireRefused takes the two results of an order that must be refused, fails the test when it was answered and returns
// the refusal.
func RequireRefused[T any](t owner.TB, reply T, replyErr error, what string) error {
	t.Helper()
	refusal, notRefused := Refused(reply, replyErr, what)
	Check(t, notRefused)
	return refusal
}

// WithCompanion is the samples in which the companion window showed.
func WithCompanion(samples []PairSample) []PairSample {
	var seen []PairSample
	for _, taken := range samples {
		if taken.Companion != nil {
			seen = append(seen, taken)
		}
	}
	return seen
}

// PairRows is samples as report rows: the milliseconds under since and each window's frame under its key.
func PairRows(samples []PairSample, since, primary, companion string) []map[string]any {
	rows := []map[string]any{}
	for _, taken := range samples {
		rows = append(rows, map[string]any{
			since:     taken.Since.Milliseconds(),
			primary:   desktopcapture.RectOrNull(taken.Primary),
			companion: desktopcapture.RectOrNull(taken.Companion),
		})
	}
	return rows
}

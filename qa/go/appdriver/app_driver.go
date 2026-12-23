// Package appdriver holds what a journey over one app's owner door needs on top of package owner:
// the step helpers, the public control door, and the DOM, pointer, window-frame and control-layout
// helpers. Every selector, label and wait comes from the caller.
package appdriver

import (
	"encoding/json"
	"fmt"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Must is must(step) for a value: the test fails with the step's error.
func Must[T any](t owner.TB, value T, err error) T {
	t.Helper()
	if err != nil {
		t.Fatalf("%v", err)
	}
	return value
}

// Check is must(step) for a step without a value.
func Check(t owner.TB, err error) {
	t.Helper()
	if err != nil {
		t.Fatalf("%v", err)
	}
}

// Named names the step in its error; a nil error stays nil.
func Named(what string, err error) error {
	if err == nil {
		return nil
	}
	return fmt.Errorf("%s: %w", what, err)
}

// Suite is the suite root the installed app uses.
func Suite() (daemon.Suite, error) {
	suite, err := daemon.PerUserDefault()
	return suite, Named("the per-user suite root", err)
}

// ConnectDoor connects to the door service as the client client.
func ConnectDoor(service, client string) (*daemon.Client, error) {
	suite, err := Suite()
	if err != nil {
		return nil, err
	}
	door, err := daemon.Connect(suite, service, client)
	if err != nil {
		return nil, fmt.Errorf("connect to %s as %s: %w", service, client, err)
	}
	return door, nil
}

// Refused takes the two results of an order that must be refused and returns its error; the second
// result is an error when the order was answered.
func Refused[T any](reply T, replyErr error, what string) (error, error) {
	if replyErr != nil {
		return replyErr, nil
	}
	shown := any(reply)
	if raw, ok := shown.(json.RawMessage); ok {
		shown = string(raw)
	}
	return nil, fmt.Errorf("%s was not refused: %v", what, shown)
}

// RunToken is the control token of this run of the app.
func RunToken(app *owner.App) (string, error) {
	token, err := owner.ReadTokenFile(app.TokenFile())
	return token, Named("the run's token", err)
}

// PublicCommand runs one named command on an app's public control door and returns its result.
func PublicCommand(service, client, name string, args any, deadline time.Duration) (json.RawMessage, error) {
	door, err := ConnectDoor(service, client)
	if err != nil {
		return nil, err
	}
	defer door.Close()
	door.SetDeadline(deadline)
	reply, err := door.Call("command", map[string]any{"name": name, "args": args})
	if err != nil {
		return nil, fmt.Errorf("the public command %s: %w", name, err)
	}
	var object map[string]json.RawMessage
	if json.Unmarshal(reply, &object) == nil {
		if inner, ok := object["result"]; ok {
			return inner, nil
		}
	}
	return reply, nil
}

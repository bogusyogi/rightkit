// Package appdriver holds what a journey in a `right-ctl qa` session needs on top of the session's own
// orders: the step helpers, and the text, palette, window-frame and control-layout checks. Every
// selector, label and wait comes from the caller. RunToken and Refused serve the refusal tests, which
// use package owner.
package appdriver

import (
	"encoding/json"
	"fmt"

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

// named names the step in its error; a nil error stays nil.
func named(what string, err error) error {
	if err == nil {
		return nil
	}
	return fmt.Errorf("%s: %w", what, err)
}

// RunToken is the control token of this run of the app.
func RunToken(app *owner.App) (string, error) {
	token, err := owner.ReadTokenFile(app.TokenFile())
	return token, named("the run's token", err)
}

package vaultscreen

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"testing"
	"time"
)

func TestANoticeChecksTheWholeNumber(t *testing.T) {
	want, err := expectedNotice("{count} items ready", 10)
	if err != nil {
		t.Fatal(err)
	}
	if !reports("10 items ready to import", want) {
		t.Fatal("the number was not found")
	}
	if reports("110 items ready", want) || reports("1 items ready", want) {
		t.Fatal("part of another number passed")
	}
	if _, err := expectedNotice("items ready", 10); err == nil {
		t.Fatal("a notice without a number passed")
	}
}

func TestAConditionThatNeverComesTrueIsAnError(t *testing.T) {
	err := WaitUntil("never", 300*time.Millisecond, func() (bool, error) { return false, nil })
	if err == nil || !strings.HasPrefix(err.Error(), "never: timed out") {
		t.Fatal("a condition that never came true passed:", err)
	}
	err = WaitUntil("broken", 300*time.Millisecond, func() (bool, error) { return true, errors.New("no window") })
	if err == nil || !strings.Contains(err.Error(), "no window") {
		t.Fatal("a probe that only errors passed:", err)
	}
}

// page answers every order with one reply, or refuses it in the words a session uses.
type page struct {
	reply  string
	refuse bool
}

func (p page) Do(method string, params map[string]any) (json.RawMessage, error) {
	if p.refuse {
		return nil, fmt.Errorf("%s %v: refused", method, params)
	}
	return json.RawMessage(p.reply), nil
}

func TestFocusIsWhatThePageSaysOfItsElement(t *testing.T) {
	for focused, reply := range map[bool]string{
		true:  `{"count":1,"matches":[{"text":"","state":{"focused":true}}]}`,
		false: `{"count":1,"matches":[{"text":"","state":{"focused":false}}]}`,
	} {
		if got, err := IsFocused(page{reply: reply}, "#field"); err != nil || got != focused {
			t.Fatalf("focused %t was read as %t: %v", focused, got, err)
		}
	}
	if got, err := IsFocused(page{reply: `{"count":0,"matches":[]}`}, "#none"); err != nil || got {
		t.Fatalf("an element that is not there has focus: %v", err)
	}
}

func TestARefusedSecretIsNotRepeated(t *testing.T) {
	err := typeKeys(page{refuse: true}, "not-to-be-printed")
	if err == nil || strings.Contains(err.Error(), "not-to-be-printed") {
		t.Fatal("the refusal repeats the secret, or passed")
	}
}

func TestControlsAreNamedOnlyWhenTheWholeListWasRead(t *testing.T) {
	named := `{"role":"button","name":"Save"}`
	if err := AssertControlsNamed(page{reply: `{"nodes":[` + named + `,{"role":"paragraph","name":""}]}`}, "the form"); err != nil {
		t.Fatal(err)
	}
	err := AssertControlsNamed(page{reply: `{"nodes":[` + named + `,{"role":"textbox","name":" "}]}`}, "the form")
	want := "1 control(s) in the form have no accessible name; roles: textbox"
	if err == nil || err.Error() != want {
		t.Fatalf("got %v, want %s", err, want)
	}
	cut := `{"nodes":[` + strings.Repeat(named+",", axLimit-1) + named + `]}`
	for what, reply := range map[string]string{"a full list": cut, "no nodes": `{"nodes":[]}`, "no list": `{}`} {
		if AssertControlsNamed(page{reply: reply}, "the form") == nil {
			t.Error("passed:", what)
		}
	}
}

func TestAControlThatNeverTakesFocusIsAnError(t *testing.T) {
	if err := TabTo(page{reply: `{"count":0,"matches":[]}`}, "#x", 3); err == nil {
		t.Fatal("focus that never arrived passed")
	}
	if _, err := Count(page{reply: `{}`}, "#x"); err == nil {
		t.Fatal("a reply without a count passed")
	}
}

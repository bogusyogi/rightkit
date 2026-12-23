package clipboard

import (
	"errors"
	"testing"
)

func TestTheRestoreRunsAfterAFailedBodyAndAFailedRestoreIsNotAPass(t *testing.T) {
	body, restore := errors.New("body"), errors.New("restore")
	restored := false
	if err := thenRestore(func() error { return body }, func() error { restored = true; return restore }); err != body {
		t.Fatalf("the body's error is lost: %v", err)
	}
	if !restored {
		t.Fatal("a failed body skipped the restore")
	}
	if err := thenRestore(func() error { return nil }, func() error { return restore }); !errors.Is(err, restore) {
		t.Fatalf("a failed restore passed: %v", err)
	}
}

func TestTheRestoreRunsWhenTheBodyPanics(t *testing.T) {
	restored := false
	func() {
		defer func() { _ = recover() }()
		_ = thenRestore(func() error { panic("body") }, func() error { restored = true; return nil })
	}()
	if !restored {
		t.Fatal("a panic skipped the restore")
	}
}

func TestAnEmptyProbeIsRefused(t *testing.T) {
	if RoundTrip("") == nil {
		t.Fatal("an empty probe was accepted")
	}
}

func TestOnlyATextCanBeSaved(t *testing.T) {
	for _, c := range []struct {
		held []kind
		want string
	}{
		{nil, ""},
		{[]kind{kindText}, ""},
		{[]kind{kindStyle, kindText}, ""},
		{[]kind{kindText, kindPicture}, "a picture"},
		{[]kind{kindText, kindFile}, "a file"},
		{[]kind{kindStyle}, "something that is not text"},
	} {
		if got := unsaved(c.held); got != c.want {
			t.Errorf("%v: %q, want %q", c.held, got, c.want)
		}
	}
}

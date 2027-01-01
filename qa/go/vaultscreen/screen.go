// Package vaultscreen is the steps a person takes in a vault app's window in a tester session: create the vault, save a
// login, lock, import a file, and reach and name controls from the keyboard. The app passes every selector, option label
// and notice in a Screen; the app makes every change itself. A step of the session that fails ends the test.
package vaultscreen

import (
	"errors"
	"fmt"
	"runtime"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

// count is the placeholder in a notice for the number of items.
const count = "{count}"

// ui is how long the window gets to answer a step.
const ui = 30 * time.Second

// Screen is one app's vault window: CSS selectors, the options the import takes and the words it reports.
type Screen struct {
	UnlockPassword string
	UnlockConfirm  string
	UnlockSubmit   string
	// RecoveryKey is the key shown once after the vault is created; RecoveryDone leaves that step.
	RecoveryKey  string
	RecoveryDone string

	Lock         string
	NewItem      string
	ItemForm     string
	ItemTemplate string
	ItemTitle    string
	ItemUsername string
	ItemOrigins  string
	ItemPassword string
	ItemSave     string

	ImportNav             string
	ImportView            string
	ImportFormat          string
	ImportFormatLabel     string
	ImportPath            string
	ImportCollection      string
	ImportCollectionLabel string
	ImportPreview         string
	ImportCommit          string
	ImportPlan            string
	ImportPlanMessage     string
	ImportDone            string
	ImportDoneMessage     string

	// ReadyNotice and ImportedNotice are the preview's and the report's words, each with {count} where the number of
	// items stands.
	ReadyNotice    string
	ImportedNotice string
	// ImportTimeout is the longest a preview or an import may take on the window.
	ImportTimeout time.Duration
}

// expectedNotice puts the number in place. A notice without {count} would not check the number, so it is refused.
func expectedNotice(notice string, items int) (string, error) {
	if !strings.Contains(notice, count) {
		return "", fmt.Errorf("the notice `%s` has no %s placeholder", notice, count)
	}
	return strings.ReplaceAll(notice, count, strconv.Itoa(items)), nil
}

func digit(b byte) bool { return b >= '0' && b <= '9' }

// reports is true when shown holds want and the number is not the tail of a longer one (10 items inside 110 items).
func reports(shown, want string) bool {
	if want == "" {
		return false
	}
	for from := 0; ; {
		at := strings.Index(shown[from:], want)
		if at < 0 {
			return false
		}
		at += from
		if !(digit(want[0]) && at > 0 && digit(shown[at-1])) {
			return true
		}
		from = at + len(want)
	}
}

// CreateVault creates the vault under password, passes the recovery step by its done button and returns the key the
// window showed. The caller decides what to do with it; nothing is printed.
func (v Screen) CreateVault(s *rightctl.Session, password string) (string, error) {
	s.Wait(v.UnlockPassword, "present", ui)
	if err := TypeSecret(s, v.UnlockPassword, password); err != nil {
		return "", err
	}
	if err := TypeSecret(s, v.UnlockConfirm, password); err != nil {
		return "", err
	}
	// The button enables on the first character, so this shows only that typing began. The keys of both fields are queued
	// ahead of the click.
	s.Wait(v.UnlockSubmit, "enabled", ui)
	// The kit step shows the key unmasked, so a wait that times out on it must save no picture.
	s.PictureOnTimeout(false)
	s.Click(v.UnlockSubmit)
	s.WaitFor(map[string]any{"selector": v.RecoveryKey, "state": "text", "nonEmpty": true}, ui)
	key, err := TextOf(s, v.RecoveryKey)
	if err != nil {
		return "", err
	}
	s.Click(v.RecoveryDone)
	s.Wait(v.RecoveryKey, "absent", ui)
	// Only now, with the key off the page. A failed step above ends the test with pictures still off.
	s.PictureOnTimeout(true)
	s.Wait(v.NewItem, "present", ui)
	return key, nil
}

// LockVault locks the vault and waits for the unlock form.
func (v Screen) LockVault(s *rightctl.Session) {
	s.Click(v.Lock)
	s.Wait(v.UnlockPassword, "present", ui)
}

// SaveLogin saves one login: a title, a user name, one origin and the password. It waits until the save button is
// enabled, then until the form closes.
func (v Screen) SaveLogin(s *rightctl.Session, title, username, origin, password string) error {
	s.Click(v.NewItem)
	s.Wait(v.ItemTemplate, "present", ui)
	s.TypeInto(v.ItemTitle, title)
	s.TypeInto(v.ItemUsername, username)
	s.TypeInto(v.ItemOrigins, origin)
	s.Wait(v.ItemPassword, "present", ui)
	if err := TypeSecret(s, v.ItemPassword, password); err != nil {
		return err
	}
	s.Wait(v.ItemSave, "enabled", ui)
	s.Click(v.ItemSave)
	s.Wait(v.ItemForm, "absent", ui)
	return nil
}

// choose chooses label in the native select at css: the select takes focus from a click and the label is typed, so the
// browser selects the matching option. On Windows the click opens the list and typing only moves inside it, so Return
// takes the option. On a Mac a click would open the system's menu on the screen, so Tab gives the focus. The option the
// select then holds must be label.
func choose(s *rightctl.Session, css, label string) error {
	if runtime.GOOS == "darwin" {
		s.FocusByTab(css)
	} else {
		s.Click(css)
	}
	if _, err := s.Do("type", map[string]any{"text": rightctl.OptionKeys(label)}); err != nil {
		return fmt.Errorf("choose `%s` in %s: %w", label, css, err)
	}
	if runtime.GOOS == "windows" {
		if _, err := s.Do("key", map[string]any{"key": "return"}); err != nil {
			return fmt.Errorf("take `%s` in %s: %w", label, css, err)
		}
	}
	s.WaitFor(map[string]any{"selector": css + " option:checked", "state": "text", "equals": label}, ui)
	return nil
}

// ImportFile imports the file at path: it chooses format and collection, types the path, previews, checks that the
// preview counts expected items, imports, and checks that the report says so. It returns the time from the preview
// click to the done notice.
func (v Screen) ImportFile(s *rightctl.Session, path string, expected int) (time.Duration, error) {
	ready, err := expectedNotice(v.ReadyNotice, expected)
	if err != nil {
		return 0, err
	}
	imported, err := expectedNotice(v.ImportedNotice, expected)
	if err != nil {
		return 0, err
	}
	if !utf8.ValidString(path) {
		return 0, errors.New("the import path is not valid text")
	}
	says := func(css, want, failure string) error {
		text, err := TextOf(s, css)
		if err != nil {
			return err
		}
		if !reports(text, want) {
			return errors.New(failure)
		}
		return nil
	}
	s.Click(v.ImportNav)
	s.Wait(v.ImportView, "present", ui)
	if err := choose(s, v.ImportFormat, v.ImportFormatLabel); err != nil {
		return 0, err
	}
	if err := choose(s, v.ImportCollection, v.ImportCollectionLabel); err != nil {
		return 0, err
	}
	s.TypeInto(v.ImportPath, path)
	started := time.Now()
	s.Click(v.ImportPreview)
	s.Wait(v.ImportPlan, "present", v.ImportTimeout)
	if err := says(v.ImportPlanMessage, ready, fmt.Sprintf("the preview did not count %d items to import", expected)); err != nil {
		return 0, err
	}
	s.Click(v.ImportCommit)
	s.Wait(v.ImportDone, "present", v.ImportTimeout)
	elapsed := time.Since(started)
	if err := says(v.ImportDoneMessage, imported, fmt.Sprintf("the import did not report %d items imported", expected)); err != nil {
		return 0, err
	}
	return elapsed, nil
}

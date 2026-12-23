// Package vaultscreen is the steps a person takes in a vault app's window: create the vault, save a login, lock, and
// import a file. The app passes every selector, option label and notice in a Screen; the app makes every change itself.
package vaultscreen

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// count is the placeholder in a notice for the number of items.
const count = "{count}"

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

// steps runs each step until one fails.
func steps(list ...func() error) error {
	for _, step := range list {
		if err := step(); err != nil {
			return err
		}
	}
	return nil
}

// CreateVault creates the vault under password, passes the recovery step by its done button and returns the key the
// window showed. The caller decides what to do with it; nothing is printed.
func (s Screen) CreateVault(app *appdriver.Driver, password string) (string, error) {
	key := ""
	err := steps(
		func() error { return app.WaitPresent(s.UnlockPassword) },
		func() error { return app.TypeInto(s.UnlockPassword, password) },
		func() error { return app.TypeInto(s.UnlockConfirm, password) },
		func() error { return app.Press(s.UnlockSubmit) },
		func() error { return app.WaitText(s.RecoveryKey) },
		func() (err error) { key, err = app.TextOf(s.RecoveryKey); return err },
		func() error { return app.Press(s.RecoveryDone) },
		func() error { return app.WaitPresent(s.NewItem) },
	)
	if err != nil {
		return "", err
	}
	return key, nil
}

// LockVault locks the vault and waits for the unlock form.
func (s Screen) LockVault(app *appdriver.Driver) error {
	if err := app.Press(s.Lock); err != nil {
		return err
	}
	return app.WaitPresent(s.UnlockPassword)
}

// SaveLogin saves one login: a title, a user name, one origin and the password. It waits until the save button is
// enabled, then until the form closes.
func (s Screen) SaveLogin(app *appdriver.Driver, title, username, origin, password string) error {
	return steps(
		func() error { return app.Press(s.NewItem) },
		func() error { return app.WaitPresent(s.ItemTemplate) },
		func() error { return app.TypeInto(s.ItemTitle, title) },
		func() error { return app.TypeInto(s.ItemUsername, username) },
		func() error { return app.TypeInto(s.ItemOrigins, origin) },
		func() error { return app.WaitPresent(s.ItemPassword) },
		func() error { return app.TypeInto(s.ItemPassword, password) },
		func() error { return app.WaitState(s.ItemSave, owner.StateEnabled) },
		func() error { return app.Press(s.ItemSave) },
		func() error {
			return appdriver.WaitUntil("the item form to close", app.UITimeout(), func() (bool, error) {
				n, err := app.Count(s.ItemForm)
				return n == 0, err
			})
		},
	)
}

// ImportFile imports the file at path: it chooses format and collection, types the path, previews, checks that the
// preview counts expected items, imports, and checks that the report says so. It returns the time from the preview
// click to the done notice.
func (s Screen) ImportFile(app *appdriver.Driver, path string, expected int) (time.Duration, error) {
	ready, err := expectedNotice(s.ReadyNotice, expected)
	if err != nil {
		return 0, err
	}
	imported, err := expectedNotice(s.ImportedNotice, expected)
	if err != nil {
		return 0, err
	}
	if !utf8.ValidString(path) {
		return 0, errors.New("the import path is not valid text")
	}
	shown := func(what, css string) func() error {
		return func() error {
			return appdriver.WaitUntil(what, s.ImportTimeout, func() (bool, error) {
				n, err := app.Count(css)
				return n > 0, err
			})
		}
	}
	says := func(css, want, failure string) func() error {
		return func() error {
			text, err := app.TextOf(css)
			if err != nil {
				return err
			}
			if !reports(text, want) {
				return errors.New(failure)
			}
			return nil
		}
	}
	var started time.Time
	var elapsed time.Duration
	err = steps(
		func() error { return app.GoTo(s.ImportNav, s.ImportView) },
		func() error { return app.ChooseOption(s.ImportFormat, s.ImportFormatLabel) },
		func() error { return app.ChooseOption(s.ImportCollection, s.ImportCollectionLabel) },
		func() error { return app.TypeInto(s.ImportPath, path) },
		func() error { started = time.Now(); return app.Press(s.ImportPreview) },
		shown("the import preview", s.ImportPlan),
		says(s.ImportPlanMessage, ready, fmt.Sprintf("the preview did not count %d items to import", expected)),
		func() error { return app.Press(s.ImportCommit) },
		shown("the import to finish", s.ImportDone),
		func() error { elapsed = time.Since(started); return nil },
		says(s.ImportDoneMessage, imported, fmt.Sprintf("the import did not report %d items imported", expected)),
	)
	if err != nil {
		return 0, err
	}
	return elapsed, nil
}

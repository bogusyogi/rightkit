package dictation

import (
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
)

// Listing is a history page as a journey reads it by the words it shows, with one Delete control a row.
type Listing struct {
	Screen appdriver.Screen
	// At gives the nav entry, the confirmation's buttons and the text of the one that deletes, and the waits.
	At HistoryPage
	// View shows that the page is open, Delete matches one control a row and Dialog is the open confirmation.
	View, Delete, Dialog string
}

// Open shows the page.
func (l Listing) Open() {
	l.Screen.Click(l.At.Nav)
	l.Screen.Wait(l.View, "present", l.At.Within)
}

// Occurrences counts words in the text of the page.
func (l Listing) Occurrences(words string) (int, error) {
	text, err := appdriver.RawBodyText(l.Screen)
	if err != nil {
		return 0, err
	}
	return liveapp.Occurrences(text, words), nil
}

// Rows counts the rows listed now.
func (l Listing) Rows(t testing.TB) int {
	t.Helper()
	found, err := appdriver.All(l.Screen, l.Delete)
	if err != nil {
		t.Fatalf("history rows: %v", err)
	}
	return len(found)
}

// Listed waits until the page shows words and returns how often.
func (l Listing) Listed(t testing.TB, words string) int {
	t.Helper()
	return liveapp.WaitUntil(t, "History lists the dictated transcript", l.At.Within, func() (int, bool, error) {
		n, err := l.Occurrences(words)
		return n, err == nil && n > 0, err
	})
}

// Confirm confirms the deletion the page asks about.
func (l Listing) Confirm(t testing.TB) {
	t.Helper()
	t.Log("the confirmation dialog opens")
	l.Screen.Wait(l.Dialog, "visible", l.At.Within)
	appdriver.Check(t, appdriver.ClickByText(l.Screen, l.At.Dialog, l.At.Confirm))
}

// WaitOccurrences waits until the page shows words want times.
func (l Listing) WaitOccurrences(t testing.TB, words string, want int) {
	t.Helper()
	liveapp.WaitUntil(t, "the deleted transcript leaves History", l.At.Within, func() (struct{}, bool, error) {
		n, err := l.Occurrences(words)
		return struct{}{}, err == nil && n == want, err
	})
}

// WaitRows waits until the page, opened again, lists want rows.
func (l Listing) WaitRows(t testing.TB, want int) {
	t.Helper()
	liveapp.WaitUntil(t, "History has listed its transcripts again after the relaunch", l.At.Within, func() (struct{}, bool, error) {
		found, err := appdriver.All(l.Screen, l.Delete)
		return struct{}{}, err == nil && len(found) == want, err
	})
}

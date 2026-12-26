package dictation

import (
	"fmt"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
)

// Cancellations reads the history tab that keeps cancelled recordings, newest first.
type Cancellations struct {
	Screen appdriver.Screen
	// At is the history page and Tab its tab of cancelled recordings.
	At  HistoryPage
	Tab HistoryTab
	// Home is the control that leaves the history page.
	Home string
	// delivery bounds the wait of Added; zero is the wait for any delivery.
	delivery time.Duration
}

// Open shows the tab.
func (c Cancellations) Open() {
	c.Screen.Click(c.At.Nav)
	c.Screen.Wait(c.Tab.Control, "present", c.At.Within)
	c.Screen.Click(c.Tab.Control)
	c.Screen.Wait(c.Tab.Control+"[aria-selected=true]", "present", c.At.Within)
	c.Screen.Wait(c.At.List, "present", c.At.Within)
}

// Texts is the transcripts listed, their whitespace collapsed.
func (c Cancellations) Texts() ([]string, error) {
	found, err := appdriver.All(c.Screen, c.At.Rows)
	if err != nil {
		return nil, fmt.Errorf("read cancelled transcripts: %w", err)
	}
	out := make([]string, 0, len(found))
	for _, row := range found {
		out = append(out, liveapp.Norm(row.Text))
	}
	return out, nil
}

// Added leaves the page, runs record and returns the transcript it added. It fails the test unless exactly one new
// transcript of at least minimum words comes to the top of the list.
func (c Cancellations) Added(t testing.TB, minimum int, record func()) string {
	t.Helper()
	c.Open()
	before, err := c.Texts()
	appdriver.Check(t, err)
	c.Screen.Click(c.Home)
	record()
	wait := c.delivery
	if wait == 0 {
		wait = deliveryWait
	}
	return liveapp.WaitUntil(t, "a new cancelled transcript was saved", wait, func() (string, bool, error) {
		c.Open()
		after, err := c.Texts()
		if err != nil {
			return "", false, err
		}
		if added, ok := addedTo(before, after, minimum); ok {
			return added, true, nil
		}
		c.Screen.Click(c.Home)
		return "", false, nil
	})
}

// WaitRemoved fails the test unless the list comes to be rows without its newest, remove, with keep still in it.
func (c Cancellations) WaitRemoved(t testing.TB, rows []string, keep, remove string) {
	t.Helper()
	liveapp.WaitUntil(t, "only the chosen transcript was removed", c.At.Within, func() (struct{}, bool, error) {
		now, err := c.Texts()
		if err != nil {
			return struct{}{}, false, err
		}
		return struct{}{}, removedNewest(now, rows, keep, remove), nil
	})
}

// addedTo is the transcript that after adds to before: exactly one new one, at the top, of at least minimum words.
func addedTo(before, after []string, minimum int) (string, bool) {
	if len(after) == len(before)+1 && slices.Equal(after[1:], before) &&
		!slices.Contains(before, after[0]) && len(strings.Fields(after[0])) >= minimum {
		return after[0], true
	}
	return "", false
}

// removedNewest says whether now is rows without its newest, remove, with keep still in it.
func removedNewest(now, rows []string, keep, remove string) bool {
	return slices.Equal(now, rows[1:]) && slices.Contains(now, keep) && !slices.Contains(now, remove)
}

// NewestFirst says whether newest heads rows and older, another transcript, is listed too.
func NewestFirst(rows []string, newest, older string) bool {
	return len(rows) != 0 && rows[0] == newest && slices.Contains(rows, older) && newest != older
}

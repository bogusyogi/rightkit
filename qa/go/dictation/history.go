package dictation

import (
	"crypto/sha256"
	"errors"
	"fmt"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/eventlog"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

const (
	claimWait     = 15 * time.Second
	historyStable = 1500 * time.Millisecond
)

// Page is the app's window as the history rows are read and deleted in it.
type Page interface {
	// All is every element at css.
	All(css string) ([]owner.DomMatch, error)
	// Present waits for an element at css.
	Present(css string) error
	Tap(css string) error
	Click(x, y float64) error
	BodyText() (string, error)
}

// HistoryTab is one list of the history page: its control and the text it shows with no rows.
type HistoryTab struct {
	Name, Control, Empty string
}

// HistoryPage is where the app keeps its history. Rows, Times and Deletes match one element per row.
type HistoryPage struct {
	Nav, List, Rows, Times, Deletes string
	// Dialog matches the buttons of an open confirmation; Confirm is the text of the one that deletes.
	Dialog, Confirm string
	Tabs            []HistoryTab
	// Within bounds the load of a list and the leaving of a deleted row.
	Within time.Duration
}

// A row is known by the hash of its text and by its time: the text is never kept or printed.
type rowKey struct {
	text [sha256.Size]byte
	time string
}

func textHash(text string) [sha256.Size]byte {
	return sha256.Sum256([]byte(liveapp.Norm(text)))
}

func countRows(rows []rowKey) map[rowKey]int {
	counts := map[rowKey]int{}
	for _, row := range rows {
		counts[row]++
	}
	return counts
}

func rowKeys(page Page, at HistoryPage) ([]rowKey, error) {
	texts, err := page.All(at.Rows)
	if err != nil {
		return nil, err
	}
	times, err := page.All(at.Times)
	if err != nil {
		return nil, err
	}
	if len(texts) != len(times) {
		return nil, fmt.Errorf("%d history texts and %d times", len(texts), len(times))
	}
	rows := make([]rowKey, len(texts))
	for i := range texts {
		rows[i] = rowKey{text: textHash(texts[i].Text), time: liveapp.Norm(times[i].Text)}
	}
	return rows, nil
}

// readTab opens tab and returns its rows once two readings agree.
func readTab(page Page, at HistoryPage, tab HistoryTab) ([]rowKey, error) {
	for _, step := range []func() error{
		func() error { return page.Present(at.Nav) },
		func() error { return page.Tap(at.Nav) },
		func() error { return page.Present(tab.Control) },
		func() error { return page.Tap(tab.Control) },
		func() error { return page.Present(tab.Control + "[aria-selected=true]") },
		func() error { return page.Present(at.List) },
	} {
		if err := step(); err != nil {
			return nil, err
		}
	}
	var last []rowKey
	read := false
	for deadline := time.Now().Add(at.Within); time.Now().Before(deadline); time.Sleep(historyStable) {
		rows, err := rowKeys(page, at)
		if err != nil {
			return nil, err
		}
		loaded := len(rows) > 0
		if !loaded {
			body, err := page.BodyText()
			if err != nil {
				return nil, err
			}
			loaded = liveapp.HasText(body, tab.Empty)
		}
		if loaded && read && slices.Equal(rows, last) {
			return rows, nil
		}
		last, read = rows, loaded
	}
	return nil, fmt.Errorf("the list did not finish loading within %v", at.Within)
}

func clickMatch(page Page, match owner.DomMatch) error {
	x, y, ok := match.Center()
	if !ok {
		return errors.New("a delete button has no box")
	}
	return page.Click(x, y)
}

// pressRow presses the delete button of rows[pick], unless the list changed since rows was read.
func pressRow(page Page, at HistoryPage, rows []rowKey, pick int) error {
	buttons, err := page.All(at.Deletes)
	if err != nil {
		return err
	}
	now, err := rowKeys(page, at)
	if err != nil {
		return err
	}
	if len(buttons) != len(now) || pick >= len(now) || now[pick] != rows[pick] {
		return errors.New("the list changed before the press; nothing was pressed")
	}
	if buttons, err = page.All(at.Deletes); err != nil {
		return err
	}
	if len(buttons) != len(now) {
		return errors.New("the list changed before the press; nothing was pressed")
	}
	return clickMatch(page, buttons[pick])
}

// deleteRow presses, confirms when the app asks, and waits until the row left the list.
func deleteRow(page Page, at HistoryPage, rows []rowKey, pick int) error {
	if err := pressRow(page, at, rows, pick); err != nil {
		return err
	}
	want := countRows(rows)[rows[pick]] - 1
	confirmed := false
	for deadline := time.Now().Add(at.Within); time.Now().Before(deadline); time.Sleep(250 * time.Millisecond) {
		now, err := rowKeys(page, at)
		if err != nil {
			return err
		}
		if countRows(now)[rows[pick]] <= want {
			return nil
		}
		if confirmed {
			continue
		}
		dialog, err := page.All(at.Dialog)
		if err != nil {
			return err
		}
		for _, button := range dialog {
			if strings.TrimSpace(button.Text) == at.Confirm {
				if err := clickMatch(page, button); err != nil {
					return err
				}
				confirmed = true
				break
			}
		}
	}
	return errors.New("the deleted row stayed listed")
}

func find(page Page, at HistoryPage, text string) ([]rowKey, int, error) {
	rows, err := rowKeys(page, at)
	if err != nil {
		return nil, 0, fmt.Errorf("history rows: %w", err)
	}
	want := textHash(text)
	pick := slices.IndexFunc(rows, func(row rowKey) bool { return row.text == want })
	if pick < 0 {
		return nil, 0, fmt.Errorf("none of the %d history rows equals the text", len(rows))
	}
	return rows, pick, nil
}

// PressDelete presses the delete button of the first listed row whose text is text.
func PressDelete(page Page, at HistoryPage, text string) error {
	rows, pick, err := find(page, at, text)
	if err != nil {
		return err
	}
	return pressRow(page, at, rows, pick)
}

// DeleteRow deletes the first listed row whose text is text and waits until it left.
func DeleteRow(page Page, at HistoryPage, text string) error {
	rows, pick, err := find(page, at, text)
	if err != nil {
		return err
	}
	return deleteRow(page, at, rows, pick)
}

// History knows which rows a journey's own recordings made, so that only those are deleted.
type History struct {
	page Page
	at   HistoryPage
	log  string
	most int
	// before and claimed count rows, one map per tab of at.Tabs.
	before, claimed []map[rowKey]int
	known           *[sha256.Size]byte
}

var tracks sync.Map

// Tracked is the history tracked for key; nil when there is none.
func Tracked(key any) *History {
	found, ok := tracks.Load(key)
	if !ok {
		return nil
	}
	return found.(*History)
}

// TrackHistory remembers the rows listed now, for at most `most` recordings of this journey. At the
// end of the test it deletes the rows those recordings added and no other; log is the app's event log.
func TrackHistory(t testing.TB, key any, page Page, at HistoryPage, log string, most int) *History {
	t.Helper()
	if len(at.Tabs) == 0 {
		t.Fatalf("the history page names no tab, so this journey's recordings could not be removed")
	}
	track := &History{page: page, at: at, log: log, most: most}
	for _, tab := range at.Tabs {
		rows, err := readTab(page, at, tab)
		if err != nil {
			t.Fatalf("read the %s history before recording: %v", tab.Name, err)
		}
		track.before = append(track.before, countRows(rows))
		track.claimed = append(track.claimed, map[rowKey]int{})
	}
	outer := Tracked(key)
	tracks.Store(key, track)
	t.Cleanup(func() {
		if outer == nil {
			tracks.Delete(key)
		} else {
			tracks.Store(key, outer)
		}
		for i, tab := range at.Tabs {
			if err := track.remove(i); err != nil {
				t.Errorf("remove the %s history rows this journey created: %v", tab.Name, err)
			}
		}
	})
	return track
}

// Expect narrows the next claim to the row whose text is text.
func (h *History) Expect(text string) {
	hash := textHash(text)
	h.known = &hash
}

func (h *History) full() bool {
	total := 0
	for _, rows := range h.claimed {
		for _, count := range rows {
			total += count
		}
	}
	return total >= h.most
}

// Claim takes the one new row of the recording that started at mark. With more than one new row that
// could be it, none is taken. A nil History claims nothing.
func (h *History) Claim(t owner.TB, mark int64) {
	t.Helper()
	if h == nil || h.full() {
		return
	}
	log, err := eventlog.Since(h.log, mark)
	if err != nil {
		t.Errorf("the app's event log: %v", err)
		return
	}
	known := h.known
	h.known = nil
	wait := claimWait
	switch {
	case strings.Contains(log, cancelSaved):
		wait = deliveryWait
	case !strings.Contains(log, deliveryRecorded):
		return
	}
	for deadline := time.Now().Add(wait); ; time.Sleep(historyStable) {
		var tabs []int
		var fresh []rowKey
		for i, tab := range h.at.Tabs {
			rows, err := readTab(h.page, h.at, tab)
			if err != nil {
				t.Errorf("read the %s history after recording: %v", tab.Name, err)
				return
			}
			for row, count := range countRows(rows) {
				if known != nil && row.text != *known {
					continue
				}
				for range count - h.before[i][row] - h.claimed[i][row] {
					tabs, fresh = append(tabs, i), append(fresh, row)
				}
			}
		}
		switch {
		case len(fresh) == 1:
			h.claimed[tabs[0]][fresh[0]]++
			return
		case len(fresh) > 1:
			t.Errorf("%d new history rows fit one recording; none was taken as this journey's", len(fresh))
			return
		case time.Now().After(deadline):
			return
		}
	}
}

func (h *History) remove(i int) error {
	tab := h.at.Tabs[i]
	for row, mine := range h.claimed[i] {
		for range mine {
			rows, err := readTab(h.page, h.at, tab)
			if err != nil {
				return err
			}
			if countRows(rows)[row] <= h.before[i][row] {
				break
			}
			if err := deleteRow(h.page, h.at, rows, slices.Index(rows, row)); err != nil {
				return err
			}
		}
	}
	rows, err := readTab(h.page, h.at, tab)
	if err != nil {
		return err
	}
	left := 0
	for row, count := range countRows(rows) {
		left += max(0, count-h.before[i][row])
	}
	if left > 0 {
		return fmt.Errorf("%d new rows could not be identified as this journey's; they were not deleted", left)
	}
	return nil
}

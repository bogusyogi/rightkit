package rightctl

// Reading what the shared views show: list counters, the find bar and an invitation's time.

import (
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// ListTotal is the total of a list counter's "... of total", which may hold thousands separators and a trailing "+".
func ListTotal(counter string) (int, bool) {
	_, after, ok := strings.Cut(counter, " of ")
	if !ok {
		return 0, false
	}
	n, err := strconv.Atoi(strings.Trim(strings.ReplaceAll(after, ",", ""), "+ "))
	return n, err == nil
}

// ListSpan is the first and last item a counter's "from-to of total" says are listed.
func ListSpan(counter string) (from, to int, ok bool) {
	span, _, found := strings.Cut(counter, " of ")
	lo, hi, ranged := strings.Cut(span, "-")
	if !found || !ranged {
		return 0, 0, false
	}
	f, err1 := strconv.Atoi(strings.TrimSpace(lo))
	t, err2 := strconv.Atoi(strings.TrimSpace(hi))
	return f, t, err1 == nil && err2 == nil
}

// FindTotal is the total of a find bar's "position/total".
func FindTotal(counter string) (int, bool) {
	_, total, _ := strings.Cut(counter, "/")
	n, err := strconv.Atoi(total)
	return n, err == nil
}

var (
	// clock is a time of day, whose digits are no day of the month.
	clock = regexp.MustCompile(`(?i)\d{1,2}:\d{2}|\d{1,2}\s*[ap]\.?m\b`)
	// zone is a zone offset, whose digits are neither a day nor a time.
	zone     = regexp.MustCompile(`(GMT|UTC)[+-]\d+(:\d+)?`)
	meridiem = regexp.MustCompile(`(?i)\b[ap]\.?m\b`)
	year     = regexp.MustCompile(`\b\d{4}\b`)
)

// InviteShows reports whether an invitation card's time starts when a form's start value does
// ("2006-01-02T15:04" or "2006-01-02"): the month and day, the year where the card names one, and the time unless
// either has none. A time without AM or PM is read on the 24-hour clock. Only what stands before the dash counts,
// the rest being the end; the card writes that dash as an en dash (mail-ui's inviteWhen).
func InviteShows(start, when string) bool {
	layout := "2006-01-02T15:04"
	if len(start) == len("2006-01-02") {
		layout = "2006-01-02"
	}
	at, err := time.Parse(layout, start)
	if err != nil {
		return false
	}
	first, _, _ := strings.Cut(when, "–")
	first = zone.ReplaceAllString(first, " ")
	has := func(pattern string) bool { return regexp.MustCompile(pattern).MatchString(first) }
	if !has(`\b`+at.Format("Jan")) || !regexp.MustCompile(fmt.Sprintf(`(^|\D)0?%d(\D|$)`, at.Day())).MatchString(clock.ReplaceAllString(first, " ")) {
		return false
	}
	if y := year.FindString(clock.ReplaceAllString(first, " ")); y != "" && y != at.Format("2006") {
		return false
	}
	// An all-day card has no time, and its form starts at 09:00.
	if layout == "2006-01-02" || !strings.Contains(first, ":") {
		return true
	}
	hour := at.Hour()
	if mark := meridiem.FindString(first); mark != "" {
		if !strings.EqualFold(mark[:1], at.Format("PM")[:1]) {
			return false
		}
		hour = (hour+11)%12 + 1
	}
	return has(fmt.Sprintf(`(^|\D)0?%d[:.]%02d`, hour, at.Minute()))
}

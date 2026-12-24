package rightctl

import "testing"

func TestCountersAreReadAsTheViewsWriteThem(t *testing.T) {
	if n, ok := ListTotal("1-50 of 1,234+"); !ok || n != 1234 {
		t.Errorf("total %d %v", n, ok)
	}
	if _, ok := ListTotal("50"); ok {
		t.Error("a counter without a total was read")
	}
	if from, to, ok := ListSpan("51-100 of 1,234"); !ok || from != 51 || to != 100 {
		t.Errorf("span %d-%d %v", from, to, ok)
	}
	if _, _, ok := ListSpan("100 of 1,234"); ok {
		t.Error("a counter without a range was read")
	}
	if n, ok := FindTotal("2/7"); !ok || n != 7 {
		t.Errorf("find %d %v", n, ok)
	}
	if _, ok := FindTotal("No results"); ok {
		t.Error("a find bar without a count was read")
	}
}

func TestAZoneOffsetIsNeitherDayNorTime(t *testing.T) {
	const when = "Tue, Mar 3, 2026, 2:30 PM GMT+5:30"
	if !InviteShows("2026-03-03T14:30", when) {
		t.Error("the same time was refused")
	}
	for _, other := range []string{"2026-03-30T14:30", "2026-03-05T14:30", "2026-03-03T17:30"} {
		if InviteShows(other, when) {
			t.Errorf("%q was accepted", other)
		}
	}
}

func TestTheYearAndTheClockOfAnInviteCount(t *testing.T) {
	const day = "Tue, 3 Mar 2026, "
	if !InviteShows("2026-03-03T14:30", day+"14:30 GMT+1") || !InviteShows("2026-03-03T02:30", day+"02:30 GMT+1") {
		t.Error("the same time was refused")
	}
	if InviteShows("2026-03-03T14:30", day+"02:30 GMT+1") || InviteShows("2026-03-03T02:30", day+"14:30 GMT+1") {
		t.Error("a time twelve hours off was accepted")
	}
	if InviteShows("2027-03-03T14:30", day+"14:30 GMT+1") || InviteShows("2027-03-03T09:00", "Tue, 3 Mar 2026 (all day)") {
		t.Error("another year was accepted")
	}
}

func TestAFormsStartIsComparedWithTheCards(t *testing.T) {
	const when = "Tue, Mar 3, 2026, 2:30 PM GMT+1 – 3:30 PM"
	if !InviteShows("2026-03-03T14:30", when) || !InviteShows("2026-03-03T09:00", "Tue, Mar 3, 2026 (all day)") {
		t.Error("the same time was refused")
	}
	for _, other := range []string{"2026-03-03T15:30", "2026-03-03T02:30", "2026-04-03T14:30", "2026-03-04T14:30", "2026-03-02T14:30", "2026-03-30T14:30", ""} {
		if InviteShows(other, when) {
			t.Errorf("%q was accepted", other)
		}
	}
}

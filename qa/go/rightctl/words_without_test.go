package rightctl

import (
	"slices"
	"testing"
)

func TestWithoutDropsEveryMatchAndLeavesTheList(t *testing.T) {
	list := []string{"a", "b", "a", "c"}
	if got := Without(list, []string{"a"}); !slices.Equal(got, []string{"b", "c"}) {
		t.Errorf("Without = %v", got)
	}
	if !slices.Equal(list, []string{"a", "b", "a", "c"}) {
		t.Errorf("the list was changed: %v", list)
	}
}

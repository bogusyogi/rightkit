package rundb

import (
	"os"
	"testing"
)

func TestAStartIsOfOneBoot(t *testing.T) {
	pid := os.Getpid()
	ticks, state := ticksOf(pid)
	if state != ProcessRunning || ticks == 0 || bootID() == "" {
		t.Fatal(ticks, state, bootID())
	}
	for name, c := range map[string]struct {
		start int64
		want  ProcessState
	}{
		"this boot":                          {ProcessStart(pid), ProcessRunning},
		"the same ticks of another boot":     {sinceBoot("another", ticks), ProcessGone},
		"the same ticks of a boot not named": {ticks, ProcessUnknown},
		"other ticks of a boot not named":    {ticks + 1, ProcessGone},
		"other ticks of this boot":           {sinceBoot(bootID(), ticks+1), ProcessGone},
	} {
		if got := StateOf(pid, c.start); got != c.want {
			t.Errorf("%s: %v, not %v", name, got, c.want)
		}
	}
	if ProcessStart(pid) < ofABoot {
		t.Error("a start with a boot can be taken for ticks")
	}
}

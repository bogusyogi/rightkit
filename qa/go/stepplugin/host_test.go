package stepplugin

import (
	"testing"
	"time"
)

func TestAHostedLinkRefusesAChildItNeverStarted(t *testing.T) {
	link := HostedLink(t)
	for range 2 {
		if _, err := link.Kill("c1"); err == nil || err.Error() != "no child `c1`" {
			t.Fatalf("got %v", err)
		}
	}
}

func TestAHostedChildIsReadByLineAnyOrToTheEnd(t *testing.T) {
	c := &hostChild{more: make(chan struct{}, 1), done: make(chan struct{})}
	read := func(until, text string, eof, timedOut bool) {
		t.Helper()
		got := c.read(until, time.Millisecond)
		if got["text"] != text || got["eof"] != eof || got["timed_out"] != timedOut {
			t.Fatalf("read %s: got %v", until, got)
		}
	}
	c.Write([]byte("one\r\ntwo"))
	read("line", "one", false, false)
	read("line", "", false, true)
	read("any", "two", false, false)
	c.Write([]byte("three"))
	read("eof", "three", false, true)
	c.Write([]byte("four"))
	close(c.done)
	read("line", "four", true, false)
	read("any", "", true, false)
}

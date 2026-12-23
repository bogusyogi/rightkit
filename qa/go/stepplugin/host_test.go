package stepplugin

import (
	"bufio"
	"flag"
	"fmt"
	"os"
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

// Not a test of its own: the program TestAHostedLinkRunsAProgramToItsEnd starts.
func TestHostedProgram(t *testing.T) {
	if flag.Arg(0) != "hosted-program" {
		t.Skip("only for the test that starts it")
	}
	line, _ := bufio.NewReader(os.Stdin).ReadString('\n')
	fmt.Print("got " + line)
	os.Exit(3)
}

func TestAHostedLinkRunsAProgramToItsEnd(t *testing.T) {
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	link := HostedLink(t)
	child, err := link.Start(self, []string{"-test.run=^TestHostedProgram$", "hosted-program"}, true, "echo")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := link.Write(child.ID, "hello\n"); err != nil {
		t.Fatal(err)
	}
	read, err := link.Read(child.ID, "line", 30_000)
	if got, _ := read.(map[string]any); err != nil || got["text"] != "got hello" {
		t.Fatalf("read: got %v, %v", read, err)
	}
	ended, err := link.Wait(child.ID, 30_000)
	if got, _ := ended.(map[string]any); err != nil || got["exited"] != true || fmt.Sprint(got["code"]) != "3" {
		t.Fatalf("wait: got %v, %v", ended, err)
	}
}

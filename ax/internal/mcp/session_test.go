package mcp

import (
	"os"
	"runtime"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/fixture"
)

func TestMain(m *testing.M) {
	fixture.Dispatch()
	os.Exit(m.Run())
}

func open(t *testing.T, kind string, passEnv ...string) *Session {
	t.Helper()
	dir := t.TempDir()
	name := "fixture"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	session, err := Open(Options{Command: fixture.Install(t, dir, name), Args: []string{fixture.Marker, "mcp-" + kind}, Cwd: dir, Timeout: 2 * time.Second, PassEnv: passEnv, MaxUnsolicited: 100})
	if err != nil {
		t.Fatalf("open %s: %v", kind, err)
	}
	t.Cleanup(func() { session.Close() })
	return session
}

func TestModernServerIsPagedToTheEnd(t *testing.T) {
	session := open(t, "good")
	if session.Initialize.Status != "pass" || session.Initialize.Era != "modern" || session.Initialize.ProtocolVersion != ModernProtocolVersion {
		t.Fatalf("initialize: %+v", session.Initialize)
	}
	if session.ToolsListError != nil || len(session.Tools) != 3 || len(session.ProtocolIssues) != 0 {
		t.Fatalf("tools %d, error %v, issues %v", len(session.Tools), session.ToolsListError, session.ProtocolIssues)
	}
	if !session.Tools[0].ReadOnly() || session.Tools[2].ReadOnly() {
		t.Fatal("readOnlyHint was not read from annotations")
	}
}

func TestUnsupportedModernVersionFails(t *testing.T) {
	session := open(t, "old-modern")
	if session.Initialize.Status != "fail" || session.Initialize.Era != "modern" || session.ToolsListError == nil {
		t.Fatalf("initialize %+v", session.Initialize)
	}
}

func TestUnreadListIsAnErrorNotAShorterList(t *testing.T) {
	for _, kind := range []string{"loop", "list-error"} {
		if session := open(t, kind); session.ToolsListError == nil {
			t.Errorf("%s: want a tools/list error", kind)
		}
	}
}

func TestMissingModernListFields(t *testing.T) {
	if session := open(t, "missing-fields"); len(session.ProtocolIssues) != 3 {
		t.Fatalf("issues: %v", session.ProtocolIssues)
	}
}

func TestUnsolicitedMessagesAreBounded(t *testing.T) {
	session := open(t, "flood")
	kept := session.Unsolicited()
	// The fixture floods 2000 notifications before every tools/list page; the session keeps its bound and counts the rest.
	total := len(kept.Messages) + kept.DroppedCount
	if !kept.Truncated || len(kept.Messages) != 100 || total == 0 || total%2000 != 0 || len(session.Tools) != 3 {
		t.Fatalf("kept %d, dropped %d, truncated %t, tools %d", len(kept.Messages), kept.DroppedCount, kept.Truncated, len(session.Tools))
	}
}

func TestFindStackTraces(t *testing.T) {
	for _, text := range []string{
		"Error: boom\n    at handler (/srv/app.js:1:1)",
		"panic: nil map\n\ngoroutine 1 [running]:\nmain.main()",
		"Traceback (most recent call last):\n  File \"a.py\", line 1",
		"thread 'main' panicked at src/main.rs:2:5",
	} {
		if len(FindStackTraces(text)) == 0 {
			t.Errorf("no trace found in %q", text)
		}
	}
	if hits := FindStackTraces("the arguments were refused: text is required"); len(hits) != 0 {
		t.Errorf("a plain message is not a stack trace: %v", hits)
	}
}
